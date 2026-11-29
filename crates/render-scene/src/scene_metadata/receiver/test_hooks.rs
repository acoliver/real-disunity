//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ReceiverReference {
    pub(crate) const fn depth(self) -> crate::renderer::depth::DepthMode {
        match self {
            Self::UncoveredProbe { depth, .. } => depth,
            Self::StoredIndependent
            | Self::FrozenIndependent
            | Self::ProbeIndependent
            | Self::HardwareProbeIndependent
            | Self::StoredProbeIndependent
            | Self::PoisonIndependent => crate::renderer::depth::DepthMode::Independent,
            Self::StoredShared
            | Self::PoisonShared
            | Self::ProbeShared
            | Self::HardwareProbeShared
            | Self::StoredProbeShared
            | Self::BlackShared => crate::renderer::depth::DepthMode::Shared,
            Self::LateCardRejection
            | Self::FrozenReuse
            | Self::NormalProducer
            | Self::MainArithmetic
            | Self::PoisonUncovered
            | Self::WithoutCardReject
            | Self::ForcedCardReject
            | Self::ProbeReuse
            | Self::HardwareProbeReuse
            | Self::StoredProbeReuse
            | Self::OffsetProbeReuse
            | Self::StoredOffsetProbeReuse => crate::renderer::depth::DepthMode::Reuse,
        }
    }
    pub(crate) const fn local(self) -> bool {
        matches!(
            self,
            Self::ProbeShared
                | Self::ProbeReuse
                | Self::BlackShared
                | Self::ProbeIndependent
                | Self::OffsetProbeReuse
                | Self::HardwareProbeShared
                | Self::HardwareProbeReuse
                | Self::HardwareProbeIndependent
        )
    }
    pub(crate) const fn probe(self) -> bool {
        matches!(
            self,
            Self::ProbeShared
                | Self::HardwareProbeShared
                | Self::HardwareProbeReuse
                | Self::HardwareProbeIndependent
                | Self::ProbeReuse
                | Self::OffsetProbeReuse
                | Self::StoredOffsetProbeReuse
                | Self::StoredProbeShared
                | Self::StoredProbeReuse
                | Self::ProbeIndependent
                | Self::StoredProbeIndependent
                | Self::BlackShared
        )
    }
}

/// The text of WGSL function `name` in `source`, from `fn` to its closing brace.
pub(crate) fn function_source<'a>(source: &'a str, name: &str) -> &'a str {
    shader::function(source, name)
}

pub(crate) fn probe_source(source: &str) -> String {
    // Preserve shading and its control flow while exposing displacements in existing MRTs.
    let mut source = source.to_owned();
    for name in ["cascaded_sunlight_visibility", "scene_prepare_card_shadow"] {
        let body = shader::function(&source, name).to_owned();
        let start = body.find("let receiver_dy = ").unwrap();
        let end = start + body[start..].find(';').unwrap() + 1;
        let assignment = &body[start..end];
        assert_eq!(body.matches(assignment).count(), 1);
        source = source.replace(
            &body,
            &body.replace(
                assignment,
                &format!(
                    "{assignment} scene_probe_dx = receiver_dx; scene_probe_dy = receiver_dy;"
                ),
            ),
        );
    }
    let source = source.replace(
        "vec4<f32>(published_environment, 1.0), vec4<f32>(published_factor, 1.0)",
        "vec4<f32>(scene_probe_dx, scene_probe_dy.x), vec4<f32>(scene_probe_dy.yz, 0.0, 0.0)",
    );
    let source = if source.contains("struct ReflectionOutput") {
        source
    } else {
        source.replace(
            "let colour = lighting.color;",
            "let colour = lighting.color + scene_probe_dx * 0.25 + scene_probe_dy * 0.5;",
        )
    };
    format!(
        "{source}
var<private> scene_probe_dx: vec3<f32>; var<private> scene_probe_dy: vec3<f32>;"
    )
}

pub(crate) fn hardware_receiver_reference(source: &str) -> String {
    arithmetic_reference::hardware_terrain(source)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ReceiverReference {
    LateCardRejection,
    NormalProducer,
    MainArithmetic,
    PoisonUncovered,
    PoisonShared,
    PoisonIndependent,
    UncoveredProbe {
        depth: crate::renderer::depth::DepthMode,
        family: poison::ConsumerFamily,
        poison: bool,
    },
    /// The runtime receivers with reused depth, without the relief card early reject.
    WithoutCardReject,
    /// The runtime receivers with reused depth, rejecting every relief card quad.
    ForcedCardReject,
    StoredShared,
    StoredIndependent,
    HardwareProbeIndependent,
    HardwareProbeShared,
    HardwareProbeReuse,
    FrozenIndependent,
    FrozenReuse,
    ProbeIndependent,
    StoredProbeIndependent,
    ProbeShared,
    ProbeReuse,
    OffsetProbeReuse,
    StoredOffsetProbeReuse,
    StoredProbeShared,
    StoredProbeReuse,
    BlackShared,
}

pub(crate) fn poison_receiver_payload(
    screen: &mut super::super::SceneMetadata,
    reference: Option<ReceiverReference>,
) {
    if matches!(
        reference,
        Some(
            ReceiverReference::PoisonUncovered
                | ReceiverReference::PoisonShared
                | ReceiverReference::PoisonIndependent
                | ReceiverReference::UncoveredProbe { poison: true, .. }
        )
    ) {
        screen.receiver.as_mut().unwrap().clear = [1.0, 2.0].map(|scale| wgpu::Color {
            r: 12344.0 * scale,
            g: -6788.0 * scale,
            b: 4320.0 * scale,
            a: -9872.0 * scale,
        });
    }
}
