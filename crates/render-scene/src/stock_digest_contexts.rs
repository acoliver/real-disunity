//! The stock digest's configuration set: the 3,072 plain-value rows over which the digest
//! enumerates object shader contexts and compares them with live renderers.

use worldrunner_render_plan::SceneSsaoReceiver;

use crate::object::contexts::enumeration::{
    ObjectContextConfig, ObjectEffects, ObjectFrameInputs, ObjectSceneInputs, PayloadFrame,
    ReflectionForward,
};
use crate::renderer::depth::DepthMode;
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::ReceiverLayout;

/// The normal bias the digest's producer rows use, matching the device test.
pub(crate) const PRODUCER_NORMAL_BIAS: f32 = 0.02;

/// The construction axes of one object context family, as plain values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Construction {
    pub taa_velocity: bool,
    pub ssao: bool,
    pub reflections: bool,
    pub receivers: bool,
}

/// The frame axes that change object text, as plain values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub depth: DepthMode,
    pub receiver_layout: ReceiverLayout,
    /// Local-light instrumentation. Live, a device without fragment-writable storage refuses it
    /// (`draw/local_light_diagnostics.rs:206`, `renderer/local_light_diagnostics.rs:4-12`); the
    /// enumeration pins the instrumented text on every row, since the text does not depend on
    /// that capability.
    pub diagnostics: bool,
}

/// The device axes that change object text, as plain values.
#[derive(Clone, Debug)]
pub(crate) struct DeviceRow {
    pub limits: wgpu::Limits,
    pub backend: wgpu::Backend,
}

/// Whether the device limits admit the second decal shape array.
pub(crate) fn two_decal_shapes(limits: &wgpu::Limits) -> bool {
    crate::draw::decals::extra_bindings(limits).next().is_some()
}

/// The refusal a configuration hits before any context is built: receiver admission of the
/// device, layout and metadata colours (`scene_metadata/receiver/admission.rs:6-23`).
pub(crate) fn buildable(
    construction: Construction,
    device: &DeviceRow,
    frame: Frame,
) -> Result<(), &'static str> {
    let output = if construction.reflections {
        MetadataOutput::Merged
    } else {
        MetadataOutput::Normal
    };
    if construction.receivers
        && crate::scene_metadata::receiver::validate_for_digest(
            &device.limits,
            frame.receiver_layout,
            crate::scene_metadata::receiver::metadata_colors(output),
        )
        .is_err()
    {
        return Err("receiver admission refuses the device and layout");
    }
    Ok(())
}

/// Every axis combination the digest enumerates, in a fixed order: the four construction
/// booleans, four texture limits, two backends, four depth modes, two scene receivers, two
/// receiver layouts (the layout only varies when receivers are resident) and two diagnostics
/// flags. The count assertion pins the product at 3,072.
pub(crate) fn configuration_set() -> Vec<(Construction, DeviceRow, SceneSsaoReceiver, Frame)> {
    let mut rows = Vec::new();
    for taa_velocity in [false, true] {
        for ssao in [false, true] {
            for reflections in [false, true] {
                for receivers in [false, true] {
                    for max_sampled_textures_per_shader_stage in [16, 19, 20, 32] {
                        for backend in [wgpu::Backend::Vulkan, wgpu::Backend::Gl] {
                            for depth in depth_modes() {
                                for scene_receiver in [
                                    SceneSsaoReceiver::Nearest,
                                    SceneSsaoReceiver::DepthAwareGather,
                                ] {
                                    for &receiver_layout in receiver_layouts(receivers) {
                                        for diagnostics in [false, true] {
                                            rows.push((
                                                Construction {
                                                    taa_velocity,
                                                    ssao,
                                                    reflections,
                                                    receivers,
                                                },
                                                DeviceRow {
                                                    limits: wgpu::Limits {
                                                        max_sampled_textures_per_shader_stage,
                                                        max_color_attachments: 8,
                                                        max_color_attachment_bytes_per_sample: 64,
                                                        ..wgpu::Limits::default()
                                                    },
                                                    backend,
                                                },
                                                scene_receiver,
                                                Frame {
                                                    depth,
                                                    receiver_layout,
                                                    diagnostics,
                                                },
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(rows.len(), 3_072, "the configuration product is 3,072 rows");
    rows
}

/// The receiver layouts a configuration enumerates: both with receivers, `Front` alone
/// without them (the layout then changes no text).
fn receiver_layouts(receivers: bool) -> &'static [ReceiverLayout] {
    if receivers {
        &[ReceiverLayout::Front, ReceiverLayout::Opposing]
    } else {
        &[ReceiverLayout::Front]
    }
}

/// Every `DepthMode` variant, listed exhaustively so a new variant fails the count assertion.
fn depth_modes() -> [DepthMode; 4] {
    [
        DepthMode::Independent,
        DepthMode::Shared,
        DepthMode::Prepass,
        DepthMode::Reuse,
    ]
}

/// The enumeration inputs of one configuration row: the whole configuration, the scene and the
/// frame. Receivers rows fit depth when neither SSAO nor reflections give them metadata, and
/// prepare a payload at the shipped bias with transmission exactly when the row's layout is
/// `Opposing`.
pub(crate) fn object_inputs(
    construction: Construction,
    device: &DeviceRow,
    receiver: SceneSsaoReceiver,
    frame: Frame,
) -> (ObjectContextConfig, ObjectSceneInputs, ObjectFrameInputs) {
    let config = ObjectContextConfig {
        effects: ObjectEffects {
            taa_velocity: construction.taa_velocity,
            ssao: construction.ssao,
            reflections: construction.reflections.then(|| ReflectionForward {
                application_ao: worldrunner_render_plan::SceneSsr::default().depth_relative_ao,
            }),
            receivers: construction.receivers,
            depth_fitting: construction.receivers
                && !construction.ssao
                && !construction.reflections,
        },
        limits: device.limits.clone(),
        backend: device.backend,
    };
    let scene = ObjectSceneInputs {
        ssao_receiver: receiver,
    };
    let inputs = ObjectFrameInputs {
        depth: frame.depth,
        diagnostics: frame.diagnostics,
        payload: construction.receivers.then_some(PayloadFrame {
            bias_bits: PRODUCER_NORMAL_BIAS.to_bits(),
            transmission: frame.receiver_layout == ReceiverLayout::Opposing,
        }),
    };
    (config, scene, inputs)
}

/// A memo key holding every value `object_context_sources` reads from its inputs: the six
/// constructor derivations, the metadata, reflection and receiver residency, the effective AO
/// receiver and the frame's diagnostics. Rows with equal keys enumerate identical contexts, and
/// the key is computed without building any text.
pub(crate) fn enumeration_key(
    config: &ObjectContextConfig,
    scene: ObjectSceneInputs,
    frame: &ObjectFrameInputs,
) -> String {
    use crate::compositor::terms::CaptureTerm;
    let terms = [
        CaptureTerm::Albedo,
        CaptureTerm::SunVisibility,
        CaptureTerm::DirectDiffuse,
        CaptureTerm::AmbientDiffuse,
        CaptureTerm::EnvironmentSpecular,
        CaptureTerm::SunSpecular,
    ]
    .map(|term| config.term(term));
    format!(
        "{:?}",
        (
            config.plain(),
            config.reflection(),
            config.shadowed(),
            config.receiver_sibling(frame),
            config.producer(frame),
            terms,
            (
                config.effects.metadata(),
                config.effects.reflections.is_some(),
                config.effects.receivers,
            ),
            crate::object::contexts::enumeration::effective_receiver(config, scene),
            frame.diagnostics,
        )
    )
}
