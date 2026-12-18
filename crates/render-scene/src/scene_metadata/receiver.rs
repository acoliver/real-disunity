//! Lossless primitive receiver displacements, produced once at pixel centres.
mod admission;
#[cfg(test)]
mod arithmetic_reference;
#[cfg(test)]
pub(crate) use arithmetic_reference::positions as main_receiver_positions;
mod cards;
#[cfg(test)]
pub(crate) use cards::reference as late_card_source;
mod backing;
pub(crate) use backing::ReceiverBacking;
mod bindings;
mod reject;
mod reservation;
pub(crate) use bindings::{SetTwo, ShadowInputs, object_layout, shadow_layout};
pub use reservation::ReceiverGradientReservation;
#[cfg(test)]
pub(crate) mod poison;
mod shader;
mod targets;
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
use test_hooks::poison_receiver_payload;
#[cfg(test)]
pub(crate) use test_hooks::{
    ReceiverReference, function_source, hardware_receiver_reference, probe_source,
};
#[cfg(test)]
mod tests;

#[cfg(test)]
mod zero_bias_tests;
use crate::shader::ForwardSourceSet;
pub(crate) use targets::ReceiverPayload;

/// The number of independently displaced receivers retained by a geometry pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReceiverLayout {
    Front,
    Opposing,
}
impl ReceiverLayout {
    pub(crate) const fn sides(self) -> u32 {
        match self {
            Self::Front => 1,
            Self::Opposing => 2,
        }
    }
    pub(crate) const fn bytes(self) -> u32 {
        self.sides() * 24
    }
    pub(crate) fn formats(self) -> Vec<wgpu::TextureFormat> {
        (0..self.sides())
            .flat_map(|_| {
                [
                    wgpu::TextureFormat::Rgba32Float,
                    wgpu::TextureFormat::Rg32Float,
                ]
            })
            .collect()
    }
    pub(crate) fn validate(
        self,
        limits: &wgpu::Limits,
        metadata_colors: u32,
    ) -> Result<(), &'static str> {
        if metadata_colors + self.sides() * 2 > limits.max_color_attachments {
            return Err("receiver displacement colour attachment count");
        }
        if metadata_colors * 8 + self.bytes() > limits.max_color_attachment_bytes_per_sample {
            return Err("receiver displacement colour attachment bytes");
        }
        Ok(())
    }
    pub(crate) fn allocations(
        self,
        size: [u32; 2],
    ) -> worldrunner_render_gpu::configuration::AllocationSet {
        let mut set = worldrunner_render_gpu::configuration::AllocationSet::default();
        for format in [
            wgpu::TextureFormat::Rgba32Float,
            wgpu::TextureFormat::Rg32Float,
        ] {
            set.texture(
                "receiver displacements",
                [size[0], size[1], self.sides()],
                format,
                [1, 1],
                1,
            );
        }
        set
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiverCapture {
    Position,
    Normal,
    #[cfg(test)]
    MainArithmetic,
}
impl ReceiverCapture {
    fn select(layout: ReceiverLayout, bias: f32, transmission: bool) -> Self {
        if bias == 0.0 && layout == ReceiverLayout::Front && !transmission {
            Self::Position
        } else {
            Self::Normal
        }
    }
}

pub(crate) fn producer_sources(
    output: super::MetadataOutput,
    layout: ReceiverLayout,
    bias: f32,
    capture: ReceiverCapture,
) -> ForwardSourceSet {
    shader::producer(output, layout, bias, capture)
}
pub(crate) fn terrain_local_source(source: &str) -> String {
    shader::terrain_local(source)
}
pub(crate) fn consumer_source(source: &str, layout: ReceiverLayout, terrain: bool) -> String {
    shader::consumer(source, layout, terrain)
}

/// The object consumer source with the relief card early reject; see [`reject`].
pub(crate) fn card_reject_source(source: &str, layout: ReceiverLayout) -> String {
    reject::card_reject_source(source, layout)
}

/// The producer sources for the stock digest contexts, built from plain values.
#[cfg(test)]
pub(crate) fn producer_sources_for_digest(
    output: super::MetadataOutput,
    layout: ReceiverLayout,
    bias: f32,
    capture: ReceiverCapture,
) -> ForwardSourceSet {
    producer_sources(output, layout, bias, capture)
}

/// The producer capture selection, for the stock digest contexts.
#[cfg(test)]
pub(crate) fn capture_select_for_digest(
    layout: ReceiverLayout,
    bias: f32,
    transmission: bool,
) -> ReceiverCapture {
    ReceiverCapture::select(layout, bias, transmission)
}

/// The relief-card admission of the device and metadata colours, for the stock digest.
#[cfg(test)]
pub(crate) fn card_reject_admitted_for_digest(
    limits: &wgpu::Limits,
    backend: wgpu::Backend,
    metadata_colors: u32,
) -> bool {
    admission::card_reject_admitted_for_digest(limits, backend, metadata_colors)
}

/// The metadata colours of the output, for the stock digest.
#[cfg(test)]
pub(crate) fn metadata_colors_for_digest(output: super::MetadataOutput) -> u32 {
    admission::metadata_colors_for_digest(output)
}

/// The relief-card selection of the frame, for the stock digest.
#[cfg(test)]
pub(crate) fn selects_card_reject_for_digest(
    admitted: bool,
    depth: crate::renderer::depth::DepthMode,
) -> bool {
    admission::selects_card_reject(admitted, depth)
}

/// The receiver admission of the device and layout, for the stock digest.
#[cfg(test)]
pub(crate) fn validate_for_digest(
    limits: &wgpu::Limits,
    layout: ReceiverLayout,
    metadata_colors: u32,
) -> Result<(), worldrunner_render_post::FrameError> {
    admission::validate_for_digest(limits, layout, metadata_colors)
}

impl crate::compositor::FrameRenderer {
    pub(crate) fn prepare_receiver_gradients(
        &mut self,
        device: &wgpu::Device,
        gpu: &crate::draw::SceneGpu,
        bias: f32,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let paired = self.targets().config().samples == 1 && gpu.has_shadow_receivers();
        if let Some(screen) = &mut self.ssao {
            if !paired {
                screen.receiver = None;
                return Ok(());
            }
            let layout = if bias != 0.0 && gpu.has_transmission() {
                ReceiverLayout::Opposing
            } else {
                ReceiverLayout::Front
            };
            if !self.receiver_gradients.admits(layout) {
                return Err(worldrunner_render_post::FrameError::UnsupportedEffect(
                    "receiver displacements exceed configured reservation",
                ));
            }
            let capture = ReceiverCapture::select(layout, bias, gpu.has_transmission());
            #[cfg(test)]
            let capture = match self.receiver_reference {
                Some(ReceiverReference::NormalProducer) => ReceiverCapture::Normal,
                Some(ReceiverReference::MainArithmetic) => ReceiverCapture::MainArithmetic,
                _ => capture,
            };
            prepare_receiver_payload(
                device,
                screen,
                gpu,
                self.receiver_gradients,
                layout,
                bias,
                capture,
            )?;
            #[cfg(test)]
            poison_receiver_payload(screen, self.receiver_reference);
        }
        Ok(())
    }
    /// The pipelines this frame's colour pass draws with: the receiver sibling of `pipelines`,
    /// with relief cards rejecting hidden fragments when the receivers admitted it and the
    /// pass reuses the prepass depth, the only mode that can attach it read-only.
    pub(crate) fn receiver_pipelines(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
        depth: crate::renderer::depth::DepthMode,
    ) -> crate::renderer::ScenePipelines {
        #[cfg(test)]
        if matches!(
            self.receiver_reference,
            Some(ReceiverReference::FrozenIndependent | ReceiverReference::FrozenReuse)
        ) {
            return pipelines.clone();
        }
        self.ssao
            .as_ref()
            .and_then(|screen| screen.receiver.as_ref())
            .map_or_else(
                || pipelines.clone(),
                |receiver| {
                    #[cfg(test)]
                    if let Some(reference) = self.receiver_reference
                        && (reference.local()
                            || reference.probe()
                            || matches!(
                                reference,
                                ReceiverReference::LateCardRejection
                                    | ReceiverReference::MainArithmetic
                                    | ReceiverReference::UncoveredProbe { .. }
                            ))
                    {
                        return pipelines.for_receiver_reference(reference, receiver.layout);
                    }
                    let reject = admission::selects_card_reject(receiver.card_reject, depth);
                    #[cfg(test)]
                    match self.receiver_reference {
                        Some(ReceiverReference::WithoutCardReject) => {
                            return pipelines.for_receiver_gradients(receiver.layout, false);
                        }
                        Some(ReceiverReference::ForcedCardReject) if reject => {
                            return pipelines.for_forced_card_reject(receiver.layout);
                        }
                        _ => {}
                    }
                    pipelines.for_receiver_gradients(receiver.layout, reject)
                },
            )
    }

    /// The frame's set-2 groups. Without receivers both are `fallback`. `card_depth` is the
    /// Opaque depth attachment, given when the selected pipelines reject relief cards.
    pub(crate) fn shadow_groups(
        &self,
        device: &wgpu::Device,
        fallback: &wgpu::BindGroup,
        map: &ShadowInputs<'_>,
        card_depth: Option<&worldrunner_render_post::AttachmentView>,
    ) -> SetTwo {
        let Some(receiver) = self
            .ssao
            .as_ref()
            .and_then(|screen| screen.receiver.as_ref())
        else {
            debug_assert!(card_depth.is_none(), "the card reject needs receivers");
            return SetTwo {
                object: fallback.clone(),
                terrain: fallback.clone(),
            };
        };
        let view = card_depth.map(|depth| {
            depth.texture().create_view(&wgpu::TextureViewDescriptor {
                label: Some("card reject depth"),
                aspect: wgpu::TextureAspect::DepthOnly,
                ..Default::default()
            })
        });
        bindings::set_two(device, receiver, map, view.as_ref())
    }
}

pub(crate) fn source_formats(source: &str) -> Vec<wgpu::TextureFormat> {
    if source.contains("const SCENE_RECEIVER_SIDES: u32 = 2u;") {
        ReceiverLayout::Opposing.formats()
    } else if source.contains("const SCENE_RECEIVER_SIDES: u32 = 1u;") {
        ReceiverLayout::Front.formats()
    } else {
        Vec::new()
    }
}

fn prepare_receiver_payload(
    device: &wgpu::Device,
    screen: &mut super::SceneMetadata,
    gpu: &crate::draw::SceneGpu,
    reservation: ReceiverGradientReservation,
    layout: ReceiverLayout,
    bias: f32,
    capture: ReceiverCapture,
) -> Result<(), worldrunner_render_post::FrameError> {
    let output = ReceiverPayload::output_for(screen);
    let colors = admission::metadata_colors(output);
    admission::validate(&device.limits(), layout, colors, gpu.terrain_surface())?;
    let card_reject =
        admission::card_reject(&device.limits(), device.adapter_info().backend, colors);
    let reserved = reservation.layout().expect("admitted receiver layout");
    screen
        .receiver_backing
        .get_or_insert_with(|| ReceiverBacking::new(device, screen.size, reserved));
    // `card_reject` follows from the device and `output`, so it needs no check of its own.
    if screen.receiver.as_ref().is_none_or(|receiver| {
        receiver.layout != layout
            || receiver.bias.to_bits() != bias.to_bits()
            || receiver.output != output
            || receiver.capture != capture
    }) {
        screen.receiver = Some(ReceiverPayload::new(
            device,
            screen,
            layout,
            bias,
            capture,
            card_reject,
        ));
    }
    Ok(())
}
