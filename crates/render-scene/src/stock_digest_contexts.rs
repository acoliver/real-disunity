//! Test-only hand enumeration of every object shader context the stock renderer builds today.
//!
//! The inventory is `tmp/port/proposals/object-context-text-inventory.md` (branch-2 workspace,
//! written against this HEAD). Every text below is produced by calling the same pure WGSL-text
//! function the renderer calls, in the same order; no text is copied or reimplemented here.
//! Device-gated decisions (the reflection-velocity colour budget and the relief-card admission)
//! are decided from plain values by the renderer's own predicates, never from a `Device`.
//! Celestial contexts are out of scope.

use worldrunner_render_plan::{SceneBlendKind, SceneSsaoReceiver};

use crate::object::program::{Caster, Entry};
use crate::renderer::depth::DepthMode;
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::ReceiverLayout;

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

/// One context the renderer builds for a configuration: its deterministic name, the entry it
/// compiles with, the stored source `Description.source` would carry, and
/// `Description.previous_transforms`, which refuses skinned programs (`object/program.rs:527`).
pub(crate) struct TodayContext {
    pub name: &'static str,
    pub entry: Entry,
    pub stored: String,
    pub previous_transforms: bool,
}

/// What a configuration's context text depends on, derived from the raw axes by the
/// production predicates. [`contexts_of`] reads only this, so configurations with equal inputs
/// build byte-identical contexts and the enumeration builds each set once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextInputs {
    pub construction: Construction,
    /// `taa_velocity` and the device colour budget both let reflection draws write velocity.
    pub reflection_velocity: bool,
    /// Receivers are resident, the device admits the relief-card reject and the frame selects it.
    pub card_reject: bool,
    pub receiver: SceneSsaoReceiver,
    pub receiver_layout: ReceiverLayout,
    pub diagnostics: bool,
}

impl TextInputs {
    /// An ordered key with one value per field, for memoising [`contexts_of`].
    pub(crate) fn key(self) -> (Construction, bool, bool, u8, ReceiverLayout, bool) {
        let receiver = match self.receiver {
            SceneSsaoReceiver::Nearest => 0,
            SceneSsaoReceiver::DepthAwareGather => 1,
        };
        (
            self.construction,
            self.reflection_velocity,
            self.card_reject,
            receiver,
            self.receiver_layout,
            self.diagnostics,
        )
    }
}

/// Derives the text inputs of one configuration with the renderer's own predicates.
pub(crate) fn text_inputs(
    construction: Construction,
    device: &DeviceRow,
    receiver: SceneSsaoReceiver,
    frame: Frame,
) -> TextInputs {
    let admitted = crate::scene_metadata::receiver::card_reject(
        &device.limits,
        device.backend,
        crate::scene_metadata::receiver::metadata_colors(metadata_output(construction)),
    );
    TextInputs {
        construction,
        reflection_velocity: construction.taa_velocity && reflection_gate(&device.limits),
        card_reject: construction.receivers
            && crate::scene_metadata::receiver::selects_card_reject(admitted, frame.depth),
        // A draw selects its AO receiver from the scene's SSAO effect and falls back to
        // `Nearest` without one (`draw.rs:640-648`), so the gather sibling exists only with SSAO.
        receiver: if construction.ssao {
            receiver
        } else {
            SceneSsaoReceiver::Nearest
        },
        receiver_layout: frame.receiver_layout,
        diagnostics: frame.diagnostics,
    }
}

/// The scene colour format every object context draws into: `validate_hdr` fixes the frame
/// format to `Rgba16Float` (`compositor/hdr.rs:79-81`), and SSAO refuses any other format
/// (`renderer.rs:160-164`, `shadows/resources.rs:389-391`).
const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Whether the device colour budget lets reflection draws write the residual, decided by
/// `velocity::reflection_velocity` (`velocity.rs:63-72`) as `reflection_writes_velocity` does
/// (`velocity.rs:75-85`).
fn reflection_gate(limits: &wgpu::Limits) -> bool {
    crate::velocity::reflection_velocity(SCENE_FORMAT, limits.max_color_attachment_bytes_per_sample)
        == crate::velocity::ReflectionVelocity::Written
}

/// The `ScenePipelines::new` stored source (`renderer.rs:167-191`): velocity, then SSAO.
fn scene_pipelines_source(construction: Construction) -> String {
    let object = if construction.taa_velocity {
        crate::velocity::object_source(crate::shader::ENVIRONMENT_WGSL)
    } else {
        crate::shader::ENVIRONMENT_WGSL.to_owned()
    };
    if construction.ssao {
        crate::ssao::ambient_source(&object)
    } else {
        object
    }
}

/// The unshadowed reflection forward stored source, exactly `ssr::forward::install` builds it
/// (`ssr/forward.rs:183-206`): `velocity_sources(STOCK, velocity, application_ao)`, with
/// `velocity = reflection_writes_velocity(device, format, taa_resident)` (`compositor.rs:392`,
/// `ssr.rs:213`) and `application_ao = settings.depth_relative_ao` (`ssr.rs:215`) at its stock
/// default. `velocity_sources` applies SSAO unconditionally.
fn reflection_forward_source(velocity: bool) -> String {
    let application_ao = worldrunner_render_plan::SceneSsr::default().depth_relative_ao;
    crate::ssr::forward::velocity_sources(
        crate::shader::ForwardSources::STOCK,
        velocity,
        application_ao,
    )
    .object
}

/// The shadowed receiver stored source, exactly `shadows::receiver_sources(ssao, reflection,
/// velocity).object` (`shadows/resources.rs:416-445`), with the reflection velocity gate of
/// `resources.rs:396-399` decided from plain values.
fn shadowed_source(construction: Construction, reflection_velocity: bool) -> String {
    let velocity = if construction.reflections {
        reflection_velocity
    } else {
        construction.taa_velocity
    };
    crate::shadows::receiver_sources(construction.ssao, construction.reflections, velocity).object
}

/// The relief-card sibling of `source`, chosen exactly as `receiver_pipelines` chooses it:
/// `card_reject` when the device admits it and the frame reuses the prepass depth, the paired
/// consumer otherwise (`renderer/specular.rs:216-235`, `scene_metadata/receiver.rs:212`).
fn receiver_sibling(source: &str, card_reject: bool, layout: ReceiverLayout) -> String {
    if card_reject {
        crate::scene_metadata::receiver::card_reject_source(source, layout)
    } else {
        crate::scene_metadata::receiver::consumer_source(source, layout, false)
    }
}

/// The depth-aware gather sibling of `source`, with the guards `for_receiver` applies
/// (`renderer/specular.rs:319-324`).
fn gather_sibling(source: &str, receiver: SceneSsaoReceiver) -> Option<String> {
    if !crate::ssao::receiver::gathers(receiver)
        || !source.contains("fn screen_ao(")
        || source.contains("fn receiver_gather(")
    {
        return None;
    }
    Some(crate::ssao::receiver::source(source, receiver))
}

/// The alpha (blend parent) stored source, exactly `alpha_context` builds it
/// (`renderer/specular.rs:158-206`) on the selected (or instrumented) sibling
/// (`draw/object_runtime/transparent.rs:33-38`): the stock text of the pass, the diagnostics
/// rewrite when the frame instruments, then the reflection replay when the selected source
/// holds `fn forward_reflection(` (`renderer/specular.rs:208-212`).
fn alpha_source(selected: &str, shadowed: bool, diagnostics: bool) -> String {
    let stock = if shadowed {
        crate::shadows::SHADOWED_WGSL
    } else {
        crate::shader::ENVIRONMENT_WGSL
    };
    let stock = if diagnostics {
        crate::renderer::local_light_diagnostics::source(stock)
    } else {
        stock.to_owned()
    };
    if selected.contains("fn forward_reflection(") {
        crate::ssr::forward::replay_source(&stock, false)
    } else {
        stock
    }
}

/// The term replay stored source for one capture term, exactly `terms::pipelines_for` builds
/// it (`compositor/terms.rs:181-220`): the capture stock (shadowed when the frame binds a
/// shadow), the term split, SSAO when the frame owns prepass metadata, and the reflection
/// replay when reflections installed their forward geometry (`terms.rs:187`).
fn term_source(term: crate::compositor::terms::CaptureTerm, construction: Construction) -> String {
    let stock = crate::shadows::capture_sources(construction.receivers);
    let split = crate::compositor::terms::term_sources(stock, term);
    crate::compositor::terms::sources(
        split,
        metadata_resident(construction),
        construction.reflections,
    )
    .object
}

/// Whether the frame owns prepass metadata: requested SSAO, enabled reflections, or (the only
/// way receivers are resident without either) shadow depth fitting (`compositor/depth_reuse.rs`
/// `prepass_metadata`; receivers live in that metadata, `scene_metadata/receiver.rs:198-203`).
/// Receivers without SSAO or reflections have metadata only when the scene authors depth
/// fitting (`compositor/hdr.rs:57-63`, `compositor/depth_reuse.rs:44-56`); without it there is
/// no prepass, producer or receiver sibling. The enumeration models the receivers renderer
/// with depth fitting authored, the configuration in which receivers draw at all.
fn metadata_resident(construction: Construction) -> bool {
    construction.ssao || construction.reflections || construction.receivers
}

/// The contexts built from `inputs`, in build order: the constructed forward when a sibling
/// replaces it, the gather sibling, the diagnostics sibling, the parent forward, alpha, blend,
/// contour, the metadata prepasses, the receiver producer, the six term replays and the caster.
/// `Err` names the refusal (inventory section 7) a context of this configuration would hit.
pub(crate) fn contexts_of(inputs: TextInputs) -> Result<Vec<TodayContext>, &'static str> {
    let construction = inputs.construction;
    let mut contexts = Vec::new();
    let constructed = constructed_source(inputs);
    let parent = if construction.receivers {
        // The constructed shadowed forward stays resident; the receiver sibling derives from it.
        contexts.push(forward_named("forward_constructed", constructed.clone()));
        if construction.reflections {
            // `FrameRenderer::hdr` installs reflections regardless of shadowing
            // (`compositor.rs:388-402`, `ssr/forward.rs:192-204`), so the unshadowed reflection
            // forward is constructed and resident; shadowed frames use only its bind group.
            contexts.push(forward_named(
                "forward_reflection_resident",
                reflection_forward_source(inputs.reflection_velocity),
            ));
        }
        receiver_sibling(&constructed, inputs.card_reject, inputs.receiver_layout)
    } else if construction.reflections {
        // The caller's `ScenePipelines::new` forward stays resident; the colour pass selects
        // the reflection forward (`compositor/depth_reuse.rs:141-149`).
        contexts.push(forward_named(
            "forward_constructed",
            scene_pipelines_source(construction),
        ));
        constructed
    } else {
        constructed
    };
    let gathered = gather_sibling(&parent, inputs.receiver);
    let selected = gathered.clone().unwrap_or_else(|| parent.clone());
    if let Some(gathered) = gathered {
        contexts.push(forward_named("gather", gathered));
    }
    if inputs.diagnostics {
        contexts.push(forward_named(
            "forward_diagnostics",
            crate::renderer::local_light_diagnostics::source(&selected),
        ));
    }
    contexts.push(forward_named("forward", parent));
    // `alpha_context` builds both with `previous_transforms: false` (`renderer/specular.rs:194`).
    let alpha = alpha_source(&selected, construction.receivers, inputs.diagnostics);
    contexts.push(TodayContext {
        name: "alpha",
        entry: Entry::Forward,
        stored: alpha.clone(),
        previous_transforms: false,
    });
    contexts.push(TodayContext {
        name: "blend",
        entry: Entry::Blend(SceneBlendKind::Straight, false),
        stored: alpha,
        previous_transforms: false,
    });
    contexts.push(contour_context(&selected)?);
    if metadata_resident(construction) {
        contexts.push(forward_named(
            "prepass",
            crate::scene_metadata::sources(MetadataOutput::Normal).object,
        ));
    }
    if construction.reflections {
        contexts.push(forward_named(
            "prepass_merged",
            crate::scene_metadata::sources(MetadataOutput::Merged).object,
        ));
    }
    if construction.receivers {
        contexts.push(producer_context(
            metadata_output(construction),
            inputs.receiver_layout,
        ));
    }
    contexts.extend(term_contexts(construction, inputs.receiver));
    if construction.receivers {
        contexts.push(caster_context()?);
    }
    Ok(contexts)
}

/// The forward text the public constructor stores: the shadowed receiver source when
/// receivers are resident, the reflection forward when reflections are installed, the
/// `ScenePipelines::new` text otherwise.
fn constructed_source(inputs: TextInputs) -> String {
    let construction = inputs.construction;
    if construction.receivers {
        shadowed_source(construction, inputs.reflection_velocity)
    } else if construction.reflections {
        reflection_forward_source(inputs.reflection_velocity)
    } else {
        scene_pipelines_source(construction)
    }
}

/// A forward-entry context built through `ScenePipelines::with_constants`, which sets
/// `previous_transforms` from the velocity marker (`renderer.rs:303`).
fn forward_named(name: &'static str, stored: String) -> TodayContext {
    TodayContext {
        name,
        entry: Entry::Forward,
        previous_transforms: stored.contains(crate::velocity::MARKER),
        stored,
    }
}

/// The normal bias the producer formats into its text. No stock value exists in render-scene;
/// this is the shipped game's `normal_bias_meters` (`crates/play/src/scene_light.rs:89`).
pub(crate) const PRODUCER_NORMAL_BIAS: f32 = 0.02;

/// The receiver producer context, exactly `ReceiverPayload::new` builds it
/// (`scene_metadata/receiver/targets.rs:28-61`): the producer sources over the frame's metadata
/// output, with the frame's layout, the normal bias and the capture `prepare_receiver_gradients`
/// selects (`scene_metadata/receiver.rs:190-216`). The `Opposing` layout is chosen only with
/// transmission and a non-zero bias (`receiver.rs:198-202`), so transmission follows the layout.
fn producer_context(output: MetadataOutput, layout: ReceiverLayout) -> TodayContext {
    let transmission = layout == ReceiverLayout::Opposing;
    let capture = crate::scene_metadata::receiver::ReceiverCapture::select(
        layout,
        PRODUCER_NORMAL_BIAS,
        transmission,
    );
    let stored = crate::scene_metadata::receiver::producer_sources(
        output,
        layout,
        PRODUCER_NORMAL_BIAS,
        capture,
    )
    .object;
    forward_named("producer", stored)
}

/// The metadata output the receiver payload reads: merged when reflections install merged
/// pipelines (`ssr/metadata.rs:20-31`, `scene_metadata/receiver/targets.rs:19-27`).
fn metadata_output(construction: Construction) -> MetadataOutput {
    if construction.reflections {
        MetadataOutput::Merged
    } else {
        MetadataOutput::Normal
    }
}

/// The six term replay contexts, in `CaptureTerm` order, each followed by its gather sibling
/// when it has one. A replay draws through `selected_pipelines` like the colour pass
/// (`compositor/terms.rs:112-134`, `draw/object_runtime.rs:578`, `draw.rs:639-652,667`), so a
/// scene whose SSAO gathers by depth builds the gather sibling of every term replay whose text
/// reads screen occlusion.
fn term_contexts(construction: Construction, receiver: SceneSsaoReceiver) -> Vec<TodayContext> {
    use crate::compositor::terms::CaptureTerm;
    let mut contexts = Vec::new();
    for (name, gather_name, term) in [
        ("term_albedo", "term_albedo_gather", CaptureTerm::Albedo),
        (
            "term_sun_visibility",
            "term_sun_visibility_gather",
            CaptureTerm::SunVisibility,
        ),
        (
            "term_direct_diffuse",
            "term_direct_diffuse_gather",
            CaptureTerm::DirectDiffuse,
        ),
        (
            "term_ambient_diffuse",
            "term_ambient_diffuse_gather",
            CaptureTerm::AmbientDiffuse,
        ),
        (
            "term_environment_specular",
            "term_environment_specular_gather",
            CaptureTerm::EnvironmentSpecular,
        ),
        (
            "term_sun_specular",
            "term_sun_specular_gather",
            CaptureTerm::SunSpecular,
        ),
    ] {
        let source = term_source(term, construction);
        let gathered = gather_sibling(&source, receiver);
        contexts.push(forward_named(name, source));
        if let Some(gathered) = gathered {
            contexts.push(forward_named(gather_name, gathered));
        }
    }
    contexts
}

/// The shadow caster context: `resources::depth_source()` (`shadows/resources.rs:148-155`),
/// independent of every configuration input, built with `previous_transforms: false`
/// (`shadows/resources.rs:107`). Its independent-depth rewrite must remove every invariant
/// position (`renderer/depth.rs:35-38`).
fn caster_context() -> Result<TodayContext, &'static str> {
    let stored = crate::shadows::depth_source();
    if DepthMode::Independent
        .vertex_source(&stored)
        .contains("@invariant")
    {
        return Err("the caster keeps an invariant position after the independent rewrite");
    }
    Ok(TodayContext {
        name: "caster",
        entry: Entry::Caster(Caster {
            compare: wgpu::CompareFunction::LessEqual,
            bias: wgpu::DepthBiasState::default(),
        }),
        stored,
        previous_transforms: false,
    })
}

/// The contour context: the parent text, a newline, and the contour shader, as
/// `Context::contour` composes it (`object/contour.rs:52-57`). It clones the parent's
/// description, so it inherits the parent's `previous_transforms`, and it refuses a parent
/// without an invariant raster position (`object/contour.rs:48-51`).
fn contour_context(parent: &str) -> Result<TodayContext, &'static str> {
    if !parent.contains("@invariant @builtin(position)") {
        return Err("contour producers must keep invariant raster positions");
    }
    Ok(TodayContext {
        name: "contour",
        entry: Entry::Contour,
        previous_transforms: parent.contains(crate::velocity::MARKER),
        stored: format!("{}\n{}", parent, include_str!("shader/contour.wgsl")),
    })
}

/// The compile-time composition of a stored source, exactly `Context::vertex` applies
/// (`object/program.rs:483-491`): the decal channel rewrite, then the skin rewrite.
pub(crate) fn composed(stored: &str, limits: &wgpu::Limits, skinned: bool) -> String {
    let source = crate::draw::decals::shader_source(stored, limits);
    if skinned {
        crate::object::skin_source::skinned_source(&source)
    } else {
        source.into_owned()
    }
}

/// Whether the decal step adds the second shape channels, the only thing it reads from the
/// limits (`draw/decals.rs:28-34`).
pub(crate) fn two_decal_shapes(limits: &wgpu::Limits) -> bool {
    crate::draw::decals::extra_bindings(limits).next().is_some()
}

/// The refusal a configuration hits before any context is built: receiver admission of the
/// device, layout and metadata colours (`scene_metadata/receiver/admission.rs:6-23`). The
/// refusals of individual contexts are the `Err` of [`contexts_of`].
pub(crate) fn buildable(
    construction: Construction,
    device: &DeviceRow,
    frame: Frame,
) -> Result<(), &'static str> {
    // The stock plan commits Rgba16Float (`compositor/stock_plan/prefix.rs:88`), so
    // `ScenePipelines::new` and the shadowed constructor accept the colour format, and the
    // [1, 1] frame config validates on every row.
    if construction.receivers
        && crate::scene_metadata::receiver::validate_for_digest(
            &device.limits,
            frame.receiver_layout,
            crate::scene_metadata::receiver::metadata_colors(metadata_output(construction)),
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

/// The R-1 inputs of one configuration row: the whole configuration and the frame. Receivers
/// rows fit depth when neither SSAO nor reflections give them metadata, as `metadata_resident`
/// models them, and prepare a payload at the shipped bias with transmission exactly when the
/// row's layout is `Opposing`.
pub(crate) fn object_inputs(
    construction: Construction,
    device: &DeviceRow,
    receiver: SceneSsaoReceiver,
    frame: Frame,
) -> (
    crate::object::contexts::enumeration::ObjectContextConfig,
    crate::object::contexts::enumeration::ObjectSceneInputs,
    crate::object::contexts::enumeration::ObjectFrameInputs,
) {
    use crate::object::contexts::enumeration::{
        ObjectContextConfig, ObjectEffects, ObjectFrameInputs, ObjectSceneInputs, PayloadFrame,
        ReflectionForward,
    };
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

#[cfg(test)]
mod tests {
    use super::{
        Construction, Frame, PRODUCER_NORMAL_BIAS, TextInputs, buildable, composed,
        configuration_set, contexts_of, metadata_output, metadata_resident, object_inputs,
        text_inputs, two_decal_shapes,
    };
    use crate::compositor::terms::CaptureTerm;
    use crate::object::contexts::enumeration::{ObjectContextConfig, ObjectFrameInputs};
    use crate::object::contexts::{ForwardOrigin, ProducerInputs, ReceiverSibling, TermInputs};
    use crate::scene_metadata::receiver::{ReceiverCapture, ReceiverLayout};

    const TERMS: [CaptureTerm; 6] = [
        CaptureTerm::Albedo,
        CaptureTerm::SunVisibility,
        CaptureTerm::DirectDiffuse,
        CaptureTerm::AmbientDiffuse,
        CaptureTerm::EnvironmentSpecular,
        CaptureTerm::SunSpecular,
    ];

    /// Every derivation agrees, field by field, with the inputs the hand enumeration builds the
    /// same row's texts from.
    #[test]
    fn derivations_agree_with_the_hand_text_inputs() {
        let mut compared = 0;
        for (construction, device, receiver, frame) in configuration_set() {
            if buildable(construction, &device, frame).is_err() {
                continue;
            }
            let hand = text_inputs(construction, &device, receiver, frame);
            let (config, _, inputs) = object_inputs(construction, &device, receiver, frame);
            let row = format!("{construction:?} {:?} {frame:?}", device.backend);
            forward_origins_agree(&config, construction, &hand, &row);
            payload_contexts_agree(&config, &inputs, construction, frame, &hand, &row);
            for term in TERMS {
                let TermInputs {
                    term: built,
                    shadowed,
                    screen,
                    gather,
                } = config.term(term);
                assert_eq!(built, term, "{row}");
                assert_eq!(shadowed, construction.receivers, "{row}");
                let expected = metadata_resident(construction).then_some(construction.reflections);
                assert_eq!(screen, expected, "{row}");
                assert_eq!(gather, None, "{row}");
            }
            compared += 1;
        }
        assert_eq!(
            compared, 3_072,
            "every row of the configuration set is buildable"
        );
    }

    fn forward_origins_agree(
        config: &ObjectContextConfig,
        construction: Construction,
        hand: &TextInputs,
        row: &str,
    ) {
        let ForwardOrigin::Plain { taa_velocity, ssao } = config.plain() else {
            panic!("the plain constructor builds a plain forward: {row}");
        };
        assert_eq!(
            (taa_velocity, ssao),
            (construction.taa_velocity, construction.ssao),
            "{row}"
        );
        match config.reflection() {
            None => assert!(!construction.reflections, "{row}"),
            Some(ForwardOrigin::Reflection {
                velocity,
                application_ao,
            }) => {
                assert!(construction.reflections, "{row}");
                assert_eq!(velocity, hand.reflection_velocity, "{row}");
                let stock = worldrunner_render_plan::SceneSsr::default().depth_relative_ao;
                assert_eq!(application_ao, stock, "{row}");
            }
            Some(other) => panic!("the reflection forward is {other:?}: {row}"),
        }
        match config.shadowed() {
            None => assert!(!construction.receivers, "{row}"),
            Some(ForwardOrigin::Shadowed {
                ssao,
                reflection,
                velocity,
            }) => {
                assert!(construction.receivers, "{row}");
                assert_eq!(ssao, construction.ssao, "{row}");
                assert_eq!(reflection, construction.reflections, "{row}");
                let expected = if construction.reflections {
                    hand.reflection_velocity
                } else {
                    construction.taa_velocity
                };
                assert_eq!(velocity, expected, "{row}");
            }
            Some(other) => panic!("the shadowed forward is {other:?}: {row}"),
        }
    }

    fn payload_contexts_agree(
        config: &ObjectContextConfig,
        inputs: &ObjectFrameInputs,
        construction: Construction,
        frame: Frame,
        hand: &TextInputs,
        row: &str,
    ) {
        let sibling = config.receiver_sibling(inputs);
        assert_eq!(sibling.is_some(), construction.receivers, "{row}");
        assert_eq!(
            sibling.is_some_and(|s| s.card_reject),
            hand.card_reject,
            "{row}"
        );
        if let Some(ReceiverSibling {
            layout,
            card_reject: _,
        }) = sibling
        {
            assert_eq!(layout, frame.receiver_layout, "{row}");
        }
        let producer = config.producer(inputs);
        assert_eq!(producer.is_some(), construction.receivers, "{row}");
        if let Some(ProducerInputs {
            output,
            layout,
            bias_bits,
            capture,
        }) = producer
        {
            assert_eq!(output, metadata_output(construction), "{row}");
            assert_eq!(layout, frame.receiver_layout, "{row}");
            assert_eq!(bias_bits, PRODUCER_NORMAL_BIAS.to_bits(), "{row}");
            let transmission = layout == ReceiverLayout::Opposing;
            let expected = ReceiverCapture::select(layout, PRODUCER_NORMAL_BIAS, transmission);
            assert_eq!(capture, expected, "{row}");
        }
    }

    /// The composer gives every stored context of the set the text `composed` gives it, for
    /// static geometry and, where the context does not write object motion, skinned geometry.
    #[test]
    fn the_composer_matches_the_vertex_composition() {
        use crate::object::compose::{ContextText, compose_object_source};
        use crate::object::layout::GeometryLayout;
        // Composition reads the limits only through the decal shapes, so one device per shape
        // class and one build per distinct text-input key cover every stored text of the set.
        let mut devices = std::collections::BTreeMap::new();
        let mut keys = std::collections::BTreeSet::new();
        let mut stored = std::collections::BTreeMap::new();
        for (construction, device, receiver, frame) in configuration_set() {
            if buildable(construction, &device, frame).is_err() {
                continue;
            }
            devices
                .entry(two_decal_shapes(&device.limits))
                .or_insert_with(|| device.limits.clone());
            let inputs = text_inputs(construction, &device, receiver, frame);
            if !keys.insert(inputs.key()) {
                continue;
            }
            for context in contexts_of(inputs).into_iter().flatten() {
                stored
                    .entry(context.stored)
                    .or_insert((context.name, context.previous_transforms));
            }
        }
        assert_eq!(devices.len(), 2, "the set varies the decal shapes");
        let mut distinct = std::collections::BTreeSet::new();
        for limits in devices.values() {
            for (source, (name, previous_transforms)) in &stored {
                let text = ContextText { source };
                let static_text = compose_object_source(text, limits, GeometryLayout::Static);
                assert_eq!(static_text, composed(source, limits, false), "{name}");
                distinct.insert(static_text);
                if !previous_transforms {
                    let skinned_text = compose_object_source(text, limits, GeometryLayout::Skinned);
                    assert_eq!(skinned_text, composed(source, limits, true), "{name}");
                    distinct.insert(skinned_text);
                }
            }
        }
        assert_eq!(
            distinct.len(),
            732,
            "every distinct composed source of the digest"
        );
    }

    fn entry_class_key(class: crate::object::contexts::EntryClass) -> &'static str {
        use crate::object::contexts::EntryClass;
        use worldrunner_render_plan::SceneBlendKind;
        match class {
            EntryClass::Forward => "forward",
            EntryClass::Blend(SceneBlendKind::Straight, false) => "blend_straight",
            EntryClass::Blend(SceneBlendKind::Straight, true) => "blend_straight_depth_write",
            EntryClass::Blend(SceneBlendKind::Premultiplied, false) => "blend_premultiplied",
            EntryClass::Blend(SceneBlendKind::Premultiplied, true) => {
                "blend_premultiplied_depth_write"
            }
            EntryClass::Blend(SceneBlendKind::Additive, false) => "blend_additive",
            EntryClass::Blend(SceneBlendKind::Additive, true) => "blend_additive_depth_write",
            EntryClass::Contour => "contour",
            EntryClass::Caster => "caster",
        }
    }

    fn first_difference(expected: &str, actual: &str) -> String {
        for (index, (left, right)) in expected.lines().zip(actual.lines()).enumerate() {
            if left != right {
                return format!("line {}:\n  hand: {left}\n  enum: {right}", index + 1);
            }
        }
        format!(
            "line count differs: hand {} vs enum {}",
            expected.lines().count(),
            actual.lines().count()
        )
    }

    /// `object_context_sources` produces the same refusal or the exact same ordered contexts,
    /// entries, motion flags and stored texts as `contexts_of` over every buildable row of the
    /// configuration set.
    #[test]
    fn object_context_sources_equal_the_hand_enumeration() {
        use crate::object::contexts::enumeration::{effective_receiver, object_context_sources};
        use crate::stock_digest_context_artefacts::configuration_key;

        type DerivedKey = (
            crate::object::contexts::ForwardOrigin,
            Option<crate::object::contexts::ForwardOrigin>,
            Option<crate::object::contexts::ForwardOrigin>,
            Option<ReceiverSibling>,
            Option<ProducerInputs>,
            [TermInputs; 6],
            bool,
            worldrunner_render_plan::SceneSsaoReceiver,
            bool,
        );

        let mut rows = 0usize;
        let mut buildable_rows = 0usize;
        let mut by_hand = std::collections::BTreeMap::new();
        let mut by_derived: Vec<(DerivedKey, _)> = Vec::new();

        for (construction, device, receiver, frame) in configuration_set() {
            rows += 1;
            if buildable(construction, &device, frame).is_err() {
                continue;
            }
            buildable_rows += 1;
            let row = configuration_key(construction, &device, receiver, frame);
            let hand = text_inputs(construction, &device, receiver, frame);
            let (config, scene, frame_inputs) =
                object_inputs(construction, &device, receiver, frame);
            let derived: DerivedKey = (
                config.plain(),
                config.reflection(),
                config.shadowed(),
                config.receiver_sibling(&frame_inputs),
                config.producer(&frame_inputs),
                TERMS.map(|term| config.term(term)),
                config.effects.metadata(),
                effective_receiver(&config, scene),
                frame_inputs.diagnostics,
            );
            let hand_key = hand.key();
            if let Some(previous) = by_hand.get(&hand_key) {
                assert_eq!(previous, &derived, "hand group key disagrees at {row}");
                continue;
            }
            if let Some((_, other_hand)) = by_derived.iter().find(|(key, _)| key == &derived) {
                panic!(
                    "two hand keys map to one derived group at {row}: {other_hand:?} vs {hand_key:?}"
                );
            }
            by_hand.insert(hand_key, derived);
            by_derived.push((derived, hand_key));

            assert_group_equal(
                &row,
                contexts_of(hand),
                object_context_sources(&config, scene, &frame_inputs),
            );
        }
        assert_eq!(rows, 3_072);
        assert_eq!(buildable_rows, 3_072);
        assert!(!by_hand.is_empty());
    }

    fn assert_group_equal(
        row: &str,
        expected: Result<Vec<super::TodayContext>, &'static str>,
        actual: Result<
            Vec<(
                crate::object::contexts::enumeration::ObjectContextId,
                crate::object::contexts::ObjectContextInputs,
                crate::object::contexts::ObjectContextSource,
            )>,
            crate::object::contexts::ContextRefusal,
        >,
    ) {
        use crate::object::contexts::enumeration::ObjectContextId;
        use crate::object::contexts::object_context_source;
        use crate::stock_digest_context_artefacts::entry_key;
        match (expected, actual) {
            (Err(expected), Err(actual)) => {
                assert_eq!(actual.to_string(), expected, "refusal at {row}");
            }
            (Ok(expected), Ok(actual)) => {
                let expected_names: Vec<_> = expected.iter().map(|c| c.name).collect();
                let actual_names: Vec<_> = actual.iter().map(|(id, _, _)| id.name()).collect();
                assert_eq!(actual_names, expected_names, "names at {row}");
                let mut order = ObjectContextId::ORDER.iter().peekable();
                for (today, (id, inputs, source)) in expected.iter().zip(&actual) {
                    while order.next_if(|&&slot| slot != *id).is_some() {}
                    assert_eq!(order.next(), Some(id), "ORDER at {row} {}", today.name);
                    assert_eq!(
                        entry_class_key(source.entry),
                        entry_key(today.entry),
                        "entry at {row} {}",
                        today.name
                    );
                    assert_eq!(
                        source.previous_transforms, today.previous_transforms,
                        "motion at {row} {}",
                        today.name
                    );
                    assert!(
                        source.source == today.stored,
                        "source mismatch at {row} {}:
{}",
                        today.name,
                        first_difference(&today.stored, &source.source)
                    );
                    assert_eq!(
                        object_context_source(*inputs).expect("enumerated inputs build"),
                        *source,
                        "round-trip at {row} {}",
                        today.name
                    );
                }
            }
            (expected, actual) => {
                panic!(
                    "refusal disagreement at {row}: hand={} enum={}",
                    expected.err().unwrap_or("ok"),
                    actual
                        .err()
                        .map_or_else(|| "ok".to_owned(), |e| e.to_string())
                );
            }
        }
    }
}
