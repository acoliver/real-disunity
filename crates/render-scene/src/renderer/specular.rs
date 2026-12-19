use super::ObjectSources;
use super::ScenePipelines;
use crate::object::contexts::{
    ForwardInputs, ForwardOrigin, ObjectContextInputs, ReceiverSibling, StoredText, TermInputs,
    TextOrigin, step,
};
#[cfg(test)]
use crate::renderer::ScenePipelineOptions;
use crate::scene_metadata::receiver::ReceiverLayout;
use std::{collections::BTreeMap, sync::Arc};
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
use test_hooks::id;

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

#[derive(Debug, Default)]
struct Variants {
    raster: parking_lot::RwLock<BTreeMap<RasterKey, ScenePipelines>>,
    diagnostics: std::sync::OnceLock<Box<ScenePipelines>>,
}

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
    pub(super) local_light_diagnostics: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Specialization {
    device: wgpu::Device,
    origin: TextOrigin,
    source: Arc<str>,
    unlit: Arc<str>,
    terrain: Arc<str>,
    shadow: ShadowLayouts,
    screen: Option<wgpu::BindGroupLayout>,
    options: Options,
    cache: Arc<Variants>,
    gather: Arc<parking_lot::RwLock<Option<ScenePipelines>>>,
    alpha: Arc<parking_lot::RwLock<Option<crate::object::program::Context>>>,
    /// The program runtime every sibling of these pipelines shares, so a terrain pipeline
    /// compiles once per context however many scenes and specializations draw with it.
    family: crate::terrain::program::Family,
    /// Receiver siblings, keyed by layout and by whether relief cards reject hidden fragments.
    receivers: Arc<parking_lot::RwLock<BTreeMap<(ReceiverLayout, bool), ScenePipelines>>>,
}
impl Specialization {
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        origin: TextOrigin,
        source: Arc<str>,
        terrain: &str,
        shadow: &ShadowLayouts,
        screen: Option<&wgpu::BindGroupLayout>,
        options: Options,
        family: &crate::terrain::program::Family,
    ) -> Self {
        let unlit: Arc<str> = super::unlit_source(&source).as_ref().into();
        Self {
            device: device.clone(),
            origin,
            source,
            unlit,
            terrain: terrain.into(),
            shadow: shadow.clone(),
            screen: screen.cloned(),
            options,
            cache: Arc::default(),
            gather: Arc::default(),
            alpha: Arc::default(),
            family: family.clone(),
            receivers: Arc::default(),
        }
    }
}
impl Specialization {
    pub(super) fn unlit_source(&self) -> &str {
        &self.unlit
    }
}

impl ScenePipelines {
    pub(crate) fn local_light_diagnostics_variant(&self) -> Self {
        let spec = &self.specialization;
        spec.cache
            .diagnostics
            .get_or_init(|| {
                let object = match &spec.origin {
                    TextOrigin::Inputs(inputs) => {
                        let parent = inputs.forward("diagnostics variant");
                        TextOrigin::Inputs(ObjectContextInputs::Forward(ForwardInputs {
                            diagnostics: true,
                            ..parent
                        }))
                    }
                    #[cfg(test)]
                    TextOrigin::Verbatim(_) => spec.origin.clone(),
                };
                let mut selected = Self::with_constants(
                    &spec.device,
                    super::SceneTarget {
                        format: self.color_format,
                        samples: self.samples,
                    },
                    ObjectSources {
                        object,
                        terrain: &spec.terrain,
                    },
                    &spec.shadow,
                    spec.screen.as_ref(),
                    Options {
                        local_light_diagnostics: true,
                        ..spec.options
                    },
                    &spec.family,
                );
                selected.ssao = self.ssao;
                Box::new(selected)
            })
            .as_ref()
            .clone()
    }

    pub(crate) fn alpha_context(&self) -> crate::object::program::Context {
        use crate::object::program::{Context, Description, DescriptionText, Entry};
        let spec = &self.specialization;
        spec.alpha
            .write()
            .get_or_insert_with(|| {
                let shadowed = spec.shadow.object.is_some();
                let reflection = self.alpha_uses_environment();
                let stored = match &spec.origin {
                    TextOrigin::Inputs(inputs) => {
                        let forward = inputs.forward("alpha");
                        assert_eq!(
                            shadowed,
                            matches!(forward.origin, ForwardOrigin::Shadowed { .. }),
                            "alpha shadow layout must match the recorded forward origin"
                        );
                        assert_eq!(
                            spec.options.local_light_diagnostics, forward.diagnostics,
                            "alpha diagnostics option must match the recorded forward inputs"
                        );
                        StoredText::built(ObjectContextInputs::Alpha(forward))
                    }
                    #[cfg(test)]
                    TextOrigin::Verbatim(text) => {
                        let source =
                            step::alpha(text, shadowed, spec.options.local_light_diagnostics);
                        StoredText::verbatim(&source, false)
                    }
                };
                let mut constants = constants(spec.options.specular).to_vec();
                raster_constants(&mut constants, spec.options.front_face);
                Context::new(
                    Description {
                        device: spec.device.clone(),
                        text: DescriptionText::Object(stored),
                        colors: vec![self.color_format],
                        samples: self.samples,
                        front_face: spec.options.front_face,
                        depth: if self.depth == super::DepthMode::Independent {
                            self.depth
                        } else {
                            super::DepthMode::Shared
                        },
                        constants,
                        frame: self.frame_layout().clone(),
                        shadow: shadowed
                            .then(|| crate::shadows::local_receiver_layout(&spec.device)),
                        screen: spec.screen.clone().filter(|_| reflection),
                        entry: Entry::Forward,
                    },
                    &spec.family,
                )
            })
            .clone()
    }

    pub(crate) fn alpha_uses_environment(&self) -> bool {
        self.specialization
            .source
            .contains("fn forward_reflection(")
    }

    /// The receiver sibling for `receiver`. With `card_reject` its relief cards discard whole
    /// quads behind the Opaque depth, which set 2 then binds at (2,5).
    pub(crate) fn for_receiver_gradients(
        &self,
        receiver: ReceiverLayout,
        card_reject: bool,
    ) -> Self {
        let spec = &self.specialization;
        spec.receivers
            .write()
            .entry((receiver, card_reject))
            .or_insert_with(|| {
                let sibling = ReceiverSibling {
                    layout: receiver,
                    card_reject,
                };
                let object = match &spec.origin {
                    TextOrigin::Inputs(inputs) => {
                        let forward = inputs.forward("receiver sibling");
                        assert!(
                            forward.gather.is_none(),
                            "receiver sibling of a gathered forward: {forward:?}"
                        );
                        assert!(
                            matches!(forward.origin, ForwardOrigin::Shadowed { .. }),
                            "only shadowed forwards build receiver siblings: {forward:?}"
                        );
                        TextOrigin::Inputs(ObjectContextInputs::Forward(ForwardInputs {
                            receiver: Some(sibling),
                            ..forward
                        }))
                    }
                    #[cfg(test)]
                    TextOrigin::Verbatim(text) => {
                        TextOrigin::Verbatim(step::receiver(text, sibling).into())
                    }
                };
                self.receiver_sibling(receiver, object, card_reject)
            })
            .clone()
    }

    /// Pipelines drawing objects with `object`. Terrain draws the plain consumer.
    fn receiver_sibling(
        &self,
        receiver: ReceiverLayout,
        object: TextOrigin,
        card_reject: bool,
    ) -> Self {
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
            ObjectSources {
                object,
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
            .raster
            .write()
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
                    ObjectSources {
                        object: spec.origin.clone(),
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
        let Some(source) = step::gather(&spec.source, receiver) else {
            return self.clone();
        };
        spec.gather
            .write()
            .get_or_insert_with(|| {
                let object = match &spec.origin {
                    TextOrigin::Inputs(ObjectContextInputs::Forward(forward)) => {
                        TextOrigin::Inputs(ObjectContextInputs::Forward(ForwardInputs {
                            gather: Some(receiver),
                            ..*forward
                        }))
                    }
                    TextOrigin::Inputs(ObjectContextInputs::Term(term)) => {
                        TextOrigin::Inputs(ObjectContextInputs::Term(TermInputs {
                            gather: Some(receiver),
                            ..*term
                        }))
                    }
                    TextOrigin::Inputs(other) => {
                        panic!("gather sibling of a {other:?} context")
                    }
                    #[cfg(test)]
                    TextOrigin::Verbatim(_) => TextOrigin::Verbatim(source.into()),
                };
                #[cfg(not(test))]
                let _ = source;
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
                    ObjectSources {
                        object,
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

    pub(crate) fn for_raster(
        &self,
        convention: worldrunner_render_plan::SceneSpecularConvention,
        front_face: wgpu::FrontFace,
    ) -> Self {
        let spec = &self.specialization;
        let options = Options {
            specular: convention.shader_options(),
            front_face,
            depth: self.depth,
            ..spec.options
        };
        if options == spec.options {
            return self.clone();
        }
        spec.cache
            .raster
            .write()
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
                    ObjectSources {
                        object: spec.origin.clone(),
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
        assert_eq!(pipelines.specialization.cache.raster.read().len(), 11);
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
    assert_eq!(pipelines.specialization.cache.raster.read().len(), 2);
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
    assert_eq!(pipelines.specialization.cache.raster.read().len(), 1);
}
