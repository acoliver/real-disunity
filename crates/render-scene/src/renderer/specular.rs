use super::ScenePipelines;
#[cfg(test)]
use crate::renderer::ScenePipelineOptions;
use crate::scene_metadata::receiver::ReceiverLayout;
use crate::shader::ForwardSources;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

pub(crate) fn unlit_source(source: &str) -> std::borrow::Cow<'_, str> {
    super::DepthMode::Independent.vertex_source(source)
}

pub(super) fn raster_constants(
    constants: &mut Vec<(&'static str, f64)>,
    front_face: wgpu::FrontFace,
) {
    if front_face == wgpu::FrontFace::Cw {
        constants.push(("SCENE_RASTER_MIRRORED", 1.0));
    }
}

pub(crate) fn constants(options: [u32; 7]) -> [(&'static str, f64); 7] {
    [
        ("SCENE_ROUGHNESS_REMAP", f64::from(options[0])),
        ("SCENE_SPECULAR_VISIBILITY", f64::from(options[1])),
        ("SCENE_SPECULAR_OCCLUSION", f64::from(options[2])),
        ("SCENE_DIRECT_DIFFUSE", f64::from(options[3])),
        ("SCENE_DISK_INTENSITY", f64::from(options[4]) / 1_000_000.0),
        ("SCENE_DISK_PEAK", f64::from(options[5]) / 1_000_000.0),
        (
            "SCENE_DISK_RADIUS",
            if options[6] == 0 {
                0.0027
            } else {
                f64::from(options[6]) / 1_000_000.0
            },
        ),
    ]
}

type RasterKey = ([u32; 7], u8, super::DepthMode);

/// Set 2 of the object and of the terrain pipelines. They differ only when the object source
/// rejects relief cards against the Opaque depth at (2,5).
#[derive(Clone, Debug, Default)]
pub(crate) struct ShadowLayouts {
    pub object: Option<wgpu::BindGroupLayout>,
    pub terrain: Option<wgpu::BindGroupLayout>,
}
impl ShadowLayouts {
    pub(crate) fn shared(layout: Option<&wgpu::BindGroupLayout>) -> Self {
        Self {
            object: layout.cloned(),
            terrain: layout.cloned(),
        }
    }
}

/// What a specialization varies besides its shader sources: the specular option values, the
/// winding and the depth mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Options {
    pub(super) specular: [u32; 7],
    pub(super) front_face: wgpu::FrontFace,
    pub(super) depth: super::DepthMode,
}

#[derive(Clone, Debug)]
pub(super) struct Specialization {
    device: wgpu::Device,
    source: Rc<str>,
    unlit: Rc<str>,
    terrain: Rc<str>,
    shadow: ShadowLayouts,
    screen: Option<wgpu::BindGroupLayout>,
    options: Options,
    cache: Rc<RefCell<BTreeMap<RasterKey, ScenePipelines>>>,
    gather: Rc<RefCell<Option<ScenePipelines>>>,
    /// The program runtime every sibling of these pipelines shares, so a terrain pipeline
    /// compiles once per context however many scenes and specializations draw with it.
    family: crate::terrain::program::Family,
    /// Receiver siblings, keyed by layout and by whether relief cards reject hidden fragments.
    receivers: Rc<RefCell<BTreeMap<(ReceiverLayout, bool), ScenePipelines>>>,
}
impl Specialization {
    pub fn new(
        device: &wgpu::Device,
        sources: ForwardSources<'_>,
        shadow: &ShadowLayouts,
        screen: Option<&wgpu::BindGroupLayout>,
        options: Options,
        family: &crate::terrain::program::Family,
    ) -> Self {
        Self {
            device: device.clone(),
            source: sources.object.into(),
            unlit: super::unlit_source(sources.object).as_ref().into(),
            terrain: sources.terrain.into(),
            shadow: shadow.clone(),
            screen: screen.cloned(),
            options,
            cache: Rc::default(),
            gather: Rc::default(),
            family: family.clone(),
            receivers: Rc::default(),
        }
    }
}
impl Specialization {
    pub(super) fn unlit_source(&self) -> &str {
        &self.unlit
    }
}

impl ScenePipelines {
    /// The receiver sibling for `receiver`. With `card_reject` its relief cards discard whole
    /// quads behind the Opaque depth, which set 2 then binds at (2,5).
    pub(crate) fn for_receiver_gradients(
        &self,
        receiver: ReceiverLayout,
        card_reject: bool,
    ) -> Self {
        use crate::scene_metadata::receiver as metadata;
        let spec = &self.specialization;
        spec.receivers
            .borrow_mut()
            .entry((receiver, card_reject))
            .or_insert_with(|| {
                let source = if card_reject {
                    metadata::card_reject_source(&spec.source, receiver)
                } else {
                    metadata::consumer_source(&spec.source, receiver, false)
                };
                self.receiver_sibling(receiver, &source, card_reject)
            })
            .clone()
    }

    /// Pipelines drawing objects with `source`. Terrain draws the plain consumer.
    fn receiver_sibling(&self, receiver: ReceiverLayout, source: &str, card_reject: bool) -> Self {
        use crate::scene_metadata::receiver as metadata;
        let spec = &self.specialization;
        let terrain = metadata::consumer_source(&spec.terrain, receiver, true);
        let layout = metadata::shadow_layout(&spec.device);
        let layouts = ShadowLayouts {
            object: Some(if card_reject {
                metadata::object_layout(&spec.device)
            } else {
                layout.clone()
            }),
            terrain: Some(layout),
        };
        let mut selected = Self::with_constants(
            &spec.device,
            super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ForwardSources {
                object: source,
                terrain: &terrain,
            },
            &layouts,
            spec.screen.as_ref(),
            spec.options,
            &spec.family,
        );
        selected.ssao = self.ssao;
        selected
    }

    /// The card-reject sibling with a compare that holds for every fragment, so every relief
    /// card quad is discarded. It shows the reject reaches the frame through the (2,5) binding.
    #[cfg(test)]
    pub(crate) fn for_forced_card_reject(&self, receiver: ReceiverLayout) -> Self {
        let spec = &self.specialization;
        let source = crate::scene_metadata::receiver::card_reject_source(&spec.source, receiver);
        let forced = source.replace("f32(clamp(value, 0.0, 1.0) > stored)", "f32(stored >= 0.0)");
        assert_ne!(forced, source, "the reject compare is present");
        self.receiver_sibling(receiver, &forced, true)
    }

    #[cfg(test)]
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
            super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ForwardSources {
                object: &sources[0],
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

    #[cfg(test)]
    fn with_uncovered_probe(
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
            super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ForwardSources {
                object: &source,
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

    #[cfg(test)]
    fn with_late_card_rejection(&self) -> Self {
        let spec = &self.specialization;
        let source = crate::scene_metadata::receiver::late_card_source(&spec.source);
        let mut selected = Self::with_constants(
            &spec.device,
            super::SceneTarget {
                format: self.color_format,
                samples: self.samples,
            },
            ForwardSources {
                object: &source,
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

    pub(crate) fn for_depth(&self, depth: super::DepthMode) -> Self {
        if depth == self.depth {
            return self.clone();
        }
        assert!(depth == super::DepthMode::Independent || self.samples == 1);
        let spec = &self.specialization;
        let options = Options {
            depth,
            ..spec.options
        };
        spec.cache
            .borrow_mut()
            .entry((
                options.specular,
                u8::from(options.front_face == wgpu::FrontFace::Cw),
                depth,
            ))
            .or_insert_with(|| {
                let mut selected = Self::with_constants(
                    &spec.device,
                    super::SceneTarget {
                        format: self.color_format,
                        samples: self.samples,
                    },
                    ForwardSources {
                        object: &spec.source,
                        terrain: &spec.terrain,
                    },
                    &spec.shadow,
                    spec.screen.as_ref(),
                    options,
                    &spec.family,
                );
                selected.ssao = self.ssao;
                selected
            })
            .clone()
    }

    pub(crate) fn has_ao_receiver(&self) -> bool {
        self.specialization.screen.is_some()
    }

    pub(crate) fn for_receiver(
        &self,
        receiver: worldrunner_render_plan::SceneSsaoReceiver,
    ) -> Self {
        let spec = &self.specialization;
        if !crate::ssao::receiver::gathers(receiver)
            || !spec.source.contains("fn screen_ao(")
            || spec.source.contains("fn receiver_gather(")
        {
            return self.clone();
        }
        spec.gather
            .borrow_mut()
            .get_or_insert_with(|| {
                let source = crate::ssao::receiver::source(&spec.source, receiver);
                let terrain = crate::ssao::receiver::source(&spec.terrain, receiver);
                let layout = if spec.source.contains("fn forward_reflection") {
                    crate::ssr::forward::receiver_layout(&spec.device, receiver)
                } else {
                    crate::ssao::receiver::layout(&spec.device)
                };
                let mut selected = Self::with_constants(
                    &spec.device,
                    super::SceneTarget {
                        format: self.color_format,
                        samples: self.samples,
                    },
                    ForwardSources {
                        object: &source,
                        terrain: &terrain,
                    },
                    &spec.shadow,
                    Some(&layout),
                    spec.options,
                    &spec.family,
                );
                selected.ssao = self.ssao;
                selected
            })
            .clone()
    }

    pub(crate) fn sky_variant(&self) -> crate::sky::Variant {
        crate::sky::Variant {
            velocity: self.writes_velocity(),
            reflection: self
                .specialization
                .source
                .contains("struct ReflectionOutput"),
            depth: if self.depth == super::DepthMode::Independent {
                self.depth
            } else {
                super::DepthMode::Shared
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn for_convention(
        &self,
        convention: worldrunner_render_plan::SceneSpecularConvention,
    ) -> Self {
        self.for_raster(convention, wgpu::FrontFace::Ccw)
    }

    pub(crate) fn for_raster(
        &self,
        convention: worldrunner_render_plan::SceneSpecularConvention,
        front_face: wgpu::FrontFace,
    ) -> Self {
        let options = Options {
            specular: convention.shader_options(),
            front_face,
            depth: self.depth,
        };
        let spec = &self.specialization;
        if options == spec.options {
            return self.clone();
        }
        spec.cache
            .borrow_mut()
            .entry((
                options.specular,
                u8::from(front_face == wgpu::FrontFace::Cw),
                options.depth,
            ))
            .or_insert_with(|| {
                let mut selected = Self::with_constants(
                    &spec.device,
                    super::SceneTarget {
                        format: self.color_format,
                        samples: self.samples,
                    },
                    ForwardSources {
                        object: &spec.source,
                        terrain: &spec.terrain,
                    },
                    &spec.shadow,
                    spec.screen.as_ref(),
                    options,
                    &spec.family,
                );
                selected.ssao = self.ssao;
                selected
            })
            .clone()
    }
}

/// Which object programs a selection draws with: two selections share their programs exactly when
/// they share the context.
#[cfg(test)]
fn id(pipelines: &ScenePipelines) -> u64 {
    pipelines.object_context().id()
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_plan::{
        SceneRoughnessRemap, SceneSpecularConvention, SceneSpecularOcclusion,
        SceneSpecularVisibility,
    };

    #[test]
    fn convention_cache_reuses_each_selection_and_preserves_default_pipelines() {
        let _session = crate::test_support::SceneTestSession::acquire();
        let context = crate::device::GpuContext::shared_for_test().unwrap();
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
        )
        .unwrap();
        for roughness in [
            SceneRoughnessRemap::Perceptual045,
            SceneRoughnessRemap::Perceptual04,
            SceneRoughnessRemap::LinearAlpha,
        ] {
            for visibility in [
                SceneSpecularVisibility::SmithCorrelated,
                SceneSpecularVisibility::SchlickSmith,
            ] {
                for occlusion in [
                    SceneSpecularOcclusion::AmbientOnly,
                    SceneSpecularOcclusion::RoughnessAware,
                ] {
                    let convention = SceneSpecularConvention {
                        roughness,
                        visibility,
                        occlusion,
                        ..Default::default()
                    };
                    let first = pipelines.for_convention(convention);
                    let again = pipelines.for_convention(convention);
                    assert_eq!(id(&first), id(&again));
                    if convention == SceneSpecularConvention::default() {
                        assert_eq!(id(&first), id(&pipelines));
                    } else {
                        assert_ne!(id(&first), id(&pipelines));
                    }
                }
            }
        }
        assert_eq!(pipelines.specialization.cache.borrow().len(), 11);
    }
}

#[cfg(test)]
#[test]
fn disk_radius_is_part_of_existing_pipeline_cache_key() {
    use worldrunner_render_plan::{SceneSpecularConvention, SceneSurfaceDisk};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let convention = |radius| SceneSpecularConvention {
        surface_disk: Some(
            SceneSurfaceDisk::new(1_000_000, 1_000_000)
                .unwrap()
                .with_angular_radius_microradians(radius)
                .unwrap(),
        ),
        ..Default::default()
    };
    let default = pipelines.for_convention(convention(2700));
    let wide = pipelines.for_convention(convention(17_453));
    assert_ne!(id(&default), id(&wide));
    assert_eq!(id(&wide), id(&pipelines.for_convention(convention(17_453))));
    assert_eq!(pipelines.specialization.cache.borrow().len(), 2);
}

#[cfg(test)]
#[test]
fn winding_uses_existing_specialization_cache_without_changing_default_pipelines() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let convention = worldrunner_render_plan::SceneSpecularConvention::default();
    let right = pipelines.for_raster(convention, wgpu::FrontFace::Ccw);
    let left = pipelines.for_raster(convention, wgpu::FrontFace::Cw);
    let again = pipelines.for_raster(convention, wgpu::FrontFace::Cw);
    assert_eq!(id(&right), id(&pipelines));
    assert_eq!(id(&left), id(&again));
    assert_ne!(id(&left), id(&right));
    assert_eq!(pipelines.specialization.cache.borrow().len(), 1);
}
