//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ScenePipelines {
    pub(crate) fn used_stock_forward_program(&self) -> bool {
        self.specialization.cache.diagnostics.get().is_none()
            && self
                .object_context()
                .has_stock_forward_program(self.frame_layout())
    }

    /// The card-reject sibling with a compare that holds for every fragment, so every relief
    /// card quad is discarded. It shows the reject reaches the frame through the (2,5) binding.
    pub(crate) fn for_forced_card_reject(&self, receiver: ReceiverLayout) -> Self {
        let spec = &self.specialization;
        let source = crate::scene_metadata::receiver::card_reject_source(&spec.source, receiver);
        let forced = source.replace("f32(clamp(value, 0.0, 1.0) > stored)", "f32(stored >= 0.0)");
        assert_ne!(forced, source, "the reject compare is present");
        self.receiver_sibling(receiver, TextOrigin::Verbatim(forced.into()), true)
    }

    pub(crate) fn for_receiver_reference(
        &self,
        reference: crate::scene_metadata::receiver::ReceiverReference,
        receiver: crate::scene_metadata::receiver::ReceiverLayout,
    ) -> Self {
        let spec = &self.specialization;
        let sources = [&spec.source, &spec.terrain].map(|source| {
            use crate::scene_metadata::receiver::ReceiverReference;
            let source = if matches!(
                reference,
                ReceiverReference::HardwareProbeShared
                    | ReceiverReference::HardwareProbeReuse
                    | ReceiverReference::HardwareProbeIndependent
            ) {
                crate::scene_metadata::receiver::hardware_receiver_reference(source)
            } else {
                source.to_string()
            };
            let source = source.as_str();
            assert!(!source.contains("scene_receiver_load("));
            assert!(source.contains("dpdx(normal) * shadow.bias.y"));
            if reference.probe() {
                let source = crate::scene_metadata::receiver::probe_source(source);
                if matches!(
                    reference,
                    crate::scene_metadata::receiver::ReceiverReference::BlackShared
                ) {
                    source.replace(
                        "scene_probe_dx = receiver_dx; scene_probe_dy = receiver_dy;",
                        "scene_probe_dx = vec3<f32>(0.0); scene_probe_dy = vec3<f32>(0.0);",
                    )
                } else if matches!(
                    reference,
                    crate::scene_metadata::receiver::ReceiverReference::OffsetProbeReuse
                        | crate::scene_metadata::receiver::ReceiverReference::StoredOffsetProbeReuse
                ) {
                    source.replace(
                        "scene_probe_dx = receiver_dx;",
                        "scene_probe_dx = receiver_dx + vec3<f32>(0.25, 0.5, 1.0);",
                    )
                } else {
                    source
                }
            } else if matches!(
                reference,
                crate::scene_metadata::receiver::ReceiverReference::MainArithmetic
            ) {
                crate::scene_metadata::receiver::main_receiver_positions(source)
            } else {
                source.to_string()
            }
        });
        let layout = crate::scene_metadata::receiver::shadow_layout(&spec.device);
        let mut selected = Self::with_constants(
            &spec.device,
            super::super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ObjectSources {
                object: TextOrigin::Verbatim(sources[0].clone().into()),
                terrain: &sources[1],
            },
            &ShadowLayouts::shared(Some(&layout)),
            spec.screen.as_ref(),
            spec.options,
            &spec.family,
        );
        selected.ssao = self.ssao;
        if reference.local() {
            selected
        } else {
            // References are the plain consumer the production frame must match.
            let selected = selected.for_receiver_gradients(receiver, false);
            if let crate::scene_metadata::receiver::ReceiverReference::UncoveredProbe {
                family,
                ..
            } = reference
            {
                return selected.with_uncovered_probe(receiver, family);
            }
            if matches!(
                reference,
                crate::scene_metadata::receiver::ReceiverReference::LateCardRejection
            ) {
                selected.with_late_card_rejection()
            } else {
                selected
            }
        }
    }

    pub(super) fn with_uncovered_probe(
        &self,
        receiver: crate::scene_metadata::receiver::ReceiverLayout,
        family: crate::scene_metadata::receiver::poison::ConsumerFamily,
    ) -> Self {
        let spec = &self.specialization;
        let source =
            crate::scene_metadata::receiver::poison::source(&spec.source, receiver, family, false);
        let terrain =
            crate::scene_metadata::receiver::poison::source(&spec.terrain, receiver, family, true);
        let mut selected = Self::with_constants(
            &spec.device,
            super::super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ObjectSources {
                object: TextOrigin::Verbatim(source.into()),
                terrain: &terrain,
            },
            &spec.shadow,
            spec.screen.as_ref(),
            spec.options,
            &spec.family,
        );
        selected.ssao = self.ssao;
        selected
    }

    pub(super) fn with_late_card_rejection(&self) -> Self {
        let spec = &self.specialization;
        let source = crate::scene_metadata::receiver::late_card_source(&spec.source);
        let mut selected = Self::with_constants(
            &spec.device,
            super::super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ObjectSources {
                object: TextOrigin::Verbatim(source.into()),
                terrain: &spec.terrain,
            },
            &spec.shadow,
            spec.screen.as_ref(),
            spec.options,
            &spec.family,
        );
        selected.ssao = self.ssao;
        selected
    }

    pub(crate) fn for_convention(
        &self,
        convention: worldrunner_render_plan::SceneSpecularConvention,
    ) -> Self {
        self.for_raster(convention, wgpu::FrontFace::Ccw)
    }
}

/// Which object programs a selection draws with: two selections share their programs exactly when
/// they share the context.
pub(crate) fn id(pipelines: &ScenePipelines) -> u64 {
    pipelines.object_context().id()
}
