//! Building the render pipelines and depth attachment the scene draws through.
//!
//! Everything upstream of here has described GPU state without ever handing it
//! to a driver for judgement: [`crate::upload`] declares bind group layouts,
//! [`crate::geometry`] declares vertex attribute locations and strides, and
//! [`crate::shader`] declares the bindings and locations the WGSL expects. Each
//! of those is a claim about what the other two are doing, checked so far only
//! by us agreeing with ourselves.
//!
//! Pipeline creation is where those claims meet. An explicit
//! [`wgpu::PipelineLayout`] is supplied rather than letting wgpu deduce one
//! from the shader, precisely because a deduced layout cannot disagree: it is
//! derived from the module and would silently accommodate whatever the shader
//! happened to declare, leaving a mismatch to surface later as a failed bind or
//! a wrongly-fed attribute. Stating the layout means a divergence between our
//! Rust and our WGSL is a creation-time error naming the binding.
//!
//! # Why the four pipelines share one layout
//!
//! The variants differ only in cull mode and fragment entry point, never in
//! resources, so they can share a single pipeline layout. That is worth doing
//! for more than tidiness: pipelines built from the same layout do not
//! invalidate each other's bind groups, so the frame uniform is bound once per
//! pass and survives every pipeline switch within it.
//!
//! # Why terrain's different layout does not break that
//!
//! Terrain cannot share the layout: it binds a grid, three texture arrays and
//! its own uniform at group 1, where the environment binds a material. But the
//! property that matters is narrower than "one layout". Bind groups survive a
//! pipeline change for every slot up to the first the two layouts disagree on,
//! and both layouts hold the *same* [`BindGroupLayout`] object at group 0, so
//! they agree there and the frame binding survives the switch to terrain and
//! back. Only group 1 is invalidated, and both paths set group 1 themselves
//! anyway. This is why `frame_layout` is created once and shared rather than
//! built again for the terrain layout: two structurally identical layouts would
//! also satisfy the rule, but sharing the object makes the agreement impossible
//! to break by editing one of them.
//!
//! # Depth
//!
//! Independent draws use 32-bit float depth. Paired single-sample metadata and
//! forward draws add stencil ownership to the same float depth representation.
//! Stencil consumption preserves the first primitive at a tied minimum depth.

pub(crate) mod depth;
pub(crate) mod local_light_diagnostics;
pub(crate) mod overlay;
mod specular;
mod terrain_access;
mod unlit;
pub(crate) use specular::{constants as specular_constants, unlit_source};

use crate::shader::rewrite::ShaderRewrite;
use depth::DepthMode;
use std::borrow::Cow;

use wgpu::{
    BindGroupLayout, ColorTargetState, ColorWrites, Device, Extent3d, FrontFace,
    ShaderModuleDescriptor, ShaderSource, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, VertexBufferLayout, VertexStepMode,
};
#[cfg(test)]
use wgpu::{
    FragmentState, MultisampleState, PipelineCompilationOptions, PipelineLayout, PolygonMode,
    PrimitiveState, PrimitiveTopology, RenderPipeline, RenderPipelineDescriptor, VertexState,
};

use crate::geometry::{DRAW_INSTANCE_STRIDE, VERTEX_STRIDE};
#[cfg(test)]
use crate::pipeline::PipelineKey;
#[cfg(test)]
use crate::shader;
use crate::shader::{ENVIRONMENT_WGSL, TERRAIN_WGSL};
use crate::upload::{frame_bind_group_layout, material_bind_group_layout};
use crate::view::Viewport;

/// Object origin and terrain source passed into [`ScenePipelines::with_constants`].
#[derive(Clone)]
struct ObjectSources<'a> {
    object: crate::object::contexts::TextOrigin,
    terrain: &'a str,
}

pub(super) struct PipelineInputs<'a> {
    device: &'a Device,
    shadow: &'a specular::ShadowLayouts,
    screen: Option<&'a BindGroupLayout>,
    options: specular::Options,
}

fn object_description(
    inputs: &PipelineInputs<'_>,
    target: SceneTarget,
    origin: &crate::object::contexts::TextOrigin,
    constants: &[(&'static str, f64)],
    frame: &BindGroupLayout,
) -> (
    crate::object::program::Description,
    std::sync::Arc<str>,
    Vec<TextureFormat>,
) {
    use crate::object::contexts::{
        ForwardInputs, ObjectContextInputs, StoredText, TextOrigin, built_or_panic,
        object_context_source,
    };
    let (stored, undiagnosed): (StoredText, std::sync::Arc<str>) = match origin {
        TextOrigin::Inputs(context_inputs) => {
            match context_inputs {
                ObjectContextInputs::Forward(forward) => assert_eq!(
                    inputs.options.local_light_diagnostics, forward.diagnostics,
                    "diagnostics option must match the recorded forward inputs"
                ),
                other => assert!(
                    !inputs.options.local_light_diagnostics,
                    "diagnostics option set on non-forward context: {other:?}"
                ),
            }
            let stored = StoredText::built(*context_inputs);
            let undiagnosed = match context_inputs {
                ObjectContextInputs::Forward(forward) if forward.diagnostics => built_or_panic(
                    object_context_source(ObjectContextInputs::Forward(ForwardInputs {
                        diagnostics: false,
                        ..*forward
                    })),
                )
                .source
                .into(),
                _ => stored.source().into(),
            };
            (stored, undiagnosed)
        }
        #[cfg(test)]
        TextOrigin::Verbatim(undiagnosed) => (
            StoredText::verbatim(undiagnosed, inputs.options.local_light_diagnostics),
            undiagnosed.clone(),
        ),
    };
    let targets = source_targets(&undiagnosed, target.format);
    let colors: Vec<TextureFormat> = targets.iter().flatten().map(|t| t.format).collect();
    let description = crate::object::program::Description {
        device: inputs.device.clone(),
        text: crate::object::program::DescriptionText::Object(stored),
        colors: colors.clone(),
        samples: target.samples,
        front_face: inputs.options.front_face,
        depth: inputs.options.depth,
        constants: constants.to_vec(),
        frame: frame.clone(),
        shadow: inputs.shadow.object.clone(),
        screen: inputs.screen.cloned(),
        entry: crate::object::program::Entry::Forward,
    };
    (description, undiagnosed, colors)
}

/// The colour format and sample count shared by a scene's pipelines.
#[derive(Clone, Copy)]
pub(crate) struct SceneTarget {
    pub(crate) format: TextureFormat,
    pub(crate) samples: u32,
}

/// Depth format for independent scene draws and light-space depth.
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;

/// The complete, closed set of pipelines a governed scene can require.
#[derive(Clone, Debug)]
pub struct ScenePipelines {
    pub(crate) color_format: TextureFormat,
    pub(crate) samples: u32,
    pub(crate) ssao: bool,
    velocity: bool,
    /// Whether relief cards discard quads behind the Opaque depth, which set 2 binds at (2,5).
    card_reject: bool,
    pub(crate) depth: DepthMode,
    frame_layout: BindGroupLayout,
    material_layout: BindGroupLayout,
    /// Terrain programs of this context on the program runtime.
    terrain_context: crate::terrain::program::Context,
    /// Object programs of this context on the program runtime, which draw the forward passes.
    object_context: crate::object::program::Context,
    /// The colour attachments of the pass the dynamic unlit-alpha material draws into, from the
    /// same target list the object pipelines have.
    unlit_colors: Vec<TextureFormat>,
    specialization: specular::Specialization,
}

/// What one set of [`ScenePipelines`] is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScenePipelineOptions {
    /// Format of the colour target the pipelines draw into.
    pub color_format: TextureFormat,
    /// Sample count of the colour and depth attachments.
    pub samples: u32,
    /// Whether the draws read the ambient-occlusion layout of a scene with SSAO and no SSR.
    /// Refused unless `color_format` is `Rgba16Float`.
    pub ssao: bool,
    /// Whether object and terrain draws also write the object-motion residual to a second
    /// `Rg16Float` colour target, for a frame renderer with TAA resident.
    ///
    /// The pass drawing with such pipelines must bind the frame renderer's velocity attachment,
    /// which [`crate::compositor::FrameEncoding::encode_scene`] does; other passes cannot use
    /// them. With `ssao` set, the SSAO metadata prepass keeps its own pipelines and writes no
    /// velocity.
    pub taa_velocity: bool,
}

impl ScenePipelineOptions {
    /// Pipelines for `color_format` and `samples` with neither SSAO nor velocity.
    #[must_use]
    pub const fn new(color_format: TextureFormat, samples: u32) -> Self {
        Self {
            color_format,
            samples,
            ssao: false,
            taa_velocity: false,
        }
    }
}

impl ScenePipelines {
    /// Builds shared layouts and terrain pipelines for `options`, refused when the device cannot
    /// render its colour format and sample count, or when SSAO is asked for in a format other
    /// than `Rgba16Float`.
    ///
    /// Material variants are shared and compiled on demand. Relief variants
    /// must not add shader compilation cost to scenes that never use them.
    pub fn new(
        device: &Device,
        options: ScenePipelineOptions,
    ) -> Result<Self, worldrunner_render_post::PostError> {
        let ScenePipelineOptions {
            color_format,
            samples,
            ssao,
            taa_velocity,
        } = options;
        if ssao && color_format != TextureFormat::Rgba16Float {
            return Err(worldrunner_render_post::PostError::UnsupportedProfile(
                "SSAO requires HDR",
            ));
        }
        worldrunner_render_post::FrameConfig::new([1, 1], color_format, samples)
            .validate_device(device)?;
        let terrain = if taa_velocity {
            crate::velocity::terrain_source(TERRAIN_WGSL)
        } else {
            TERRAIN_WGSL.to_owned()
        };
        let target = SceneTarget {
            format: color_format,
            samples,
        };
        let object = crate::object::contexts::ObjectContextInputs::Forward(
            crate::object::contexts::ForwardInputs {
                origin: crate::object::contexts::ForwardOrigin::Plain { taa_velocity, ssao },
                receiver: None,
                gather: None,
                diagnostics: false,
            },
        );
        if !ssao {
            return Ok(Self::from_inputs(
                device, target, object, &terrain, None, None,
            ));
        }
        let layout = crate::ssao::ambient_layout(device);
        Ok(Self::from_inputs(
            device,
            target,
            object,
            &crate::ssao::ambient_source(&terrain),
            None,
            Some(&layout),
        ))
    }

    /// Whether these pipelines write the velocity target.
    #[must_use]
    pub const fn writes_velocity(&self) -> bool {
        self.velocity
    }

    /// Pipelines whose object context is built from recorded `object` inputs and whose terrain
    /// draws `terrain_source`.
    pub(crate) fn from_inputs(
        device: &Device,
        target: SceneTarget,
        object: crate::object::contexts::ObjectContextInputs,
        terrain_source: &str,
        shadow_layout: Option<&BindGroupLayout>,
        screen_layout: Option<&BindGroupLayout>,
    ) -> Self {
        Self::with_constants(
            device,
            target,
            ObjectSources {
                object: crate::object::contexts::TextOrigin::Inputs(object),
                terrain: terrain_source,
            },
            &specular::ShadowLayouts::shared(shadow_layout),
            screen_layout,
            specular::Options {
                specular: [0; 7],
                front_face: FrontFace::Ccw,
                depth: DepthMode::Independent,
                local_light_diagnostics: false,
            },
            &crate::terrain::program::Family::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_environment(
        device: &Device,
        target: SceneTarget,
        source: &str,
        terrain_source: &str,
        shadow_layout: Option<&BindGroupLayout>,
    ) -> Self {
        Self::with_screen_space(device, target, source, terrain_source, shadow_layout, None)
    }

    #[cfg(test)]
    pub(crate) fn with_screen_space(
        device: &Device,
        target: SceneTarget,
        source: &str,
        terrain_source: &str,
        shadow_layout: Option<&BindGroupLayout>,
        screen_layout: Option<&BindGroupLayout>,
    ) -> Self {
        Self::with_constants(
            device,
            target,
            ObjectSources {
                object: crate::object::contexts::TextOrigin::Verbatim(source.into()),
                terrain: terrain_source,
            },
            &specular::ShadowLayouts::shared(shadow_layout),
            screen_layout,
            specular::Options {
                specular: [0; 7],
                front_face: FrontFace::Ccw,
                depth: DepthMode::Independent,
                local_light_diagnostics: false,
            },
            &crate::terrain::program::Family::default(),
        )
    }

    fn with_constants(
        device: &Device,
        target: SceneTarget,
        sources: ObjectSources<'_>,
        shadow_layout: &specular::ShadowLayouts,
        screen_layout: Option<&BindGroupLayout>,
        options: specular::Options,
        family: &crate::terrain::program::Family,
    ) -> Self {
        let diagnostic_terrain = options
            .local_light_diagnostics
            .then(|| local_light_diagnostics::source(sources.terrain));
        let terrain_source = diagnostic_terrain.as_deref().unwrap_or(sources.terrain);
        let mut constants = specular::constants(options.specular).to_vec();
        specular::raster_constants(&mut constants, options.front_face);
        let SceneTarget {
            format: color_format,
            samples,
        } = target;
        let frame_layout = if options.local_light_diagnostics {
            local_light_diagnostics::frame_layout(device)
        } else {
            frame_bind_group_layout(device)
        };
        let material_layout = material_bind_group_layout(device);
        let inputs = PipelineInputs {
            device,
            shadow: shadow_layout,
            screen: screen_layout,
            options,
        };
        let (object_description, undiagnosed, colors) =
            object_description(&inputs, target, &sources.object, &constants, &frame_layout);
        let terrain_context = crate::terrain::program::Context::new(
            crate::terrain::program::Description {
                device: device.clone(),
                terrain_source: terrain_source.into(),
                colors: colors.clone(),
                samples,
                front_face: options.front_face,
                depth: options.depth,
                constants,
                frame: frame_layout.clone(),
                shadow: shadow_layout.terrain.clone(),
                screen: screen_layout.cloned(),
            },
            family,
        );
        let object_context = crate::object::program::Context::new(object_description, family);
        let velocity = undiagnosed.contains(crate::velocity::MARKER);
        let card_reject = undiagnosed.contains("fn scene_receiver_hidden(");
        Self {
            specialization: specular::Specialization::new(
                &inputs,
                sources.object,
                undiagnosed,
                sources.terrain,
                family,
            ),
            terrain_context,
            object_context,
            color_format,
            samples,
            depth: options.depth,
            ssao: screen_layout.is_some(),
            velocity,
            card_reject,
            frame_layout,
            material_layout,
            unlit_colors: colors,
        }
    }

    /// The pass the dynamic unlit-alpha material draws into with these pipelines: their colour
    /// targets, the scene's depth format and their sample count.
    pub(crate) fn unlit_signature(
        &self,
    ) -> Result<
        worldrunner_render_program::runtime::TargetSignature,
        worldrunner_render_program::error::ProgramError,
    > {
        worldrunner_render_program::runtime::TargetSignature::attachments(
            &self.unlit_colors,
            Some(self.depth.format()),
            self.samples,
        )
    }

    /// Whether the colour pass must attach its depth read-only and bind it at (2,5).
    pub(crate) const fn card_reject(&self) -> bool {
        self.card_reject
    }

    /// The shader source the dynamic unlit-alpha material's entry points are read from.
    pub(crate) fn unlit_source(&self) -> &str {
        self.specialization.unlit_source()
    }

    /// Returns the layout frame bind groups must be built against.
    #[must_use]
    pub const fn frame_layout(&self) -> &BindGroupLayout {
        &self.frame_layout
    }

    /// Returns the layout material bind groups must be built against.
    #[must_use]
    pub const fn material_layout(&self) -> &BindGroupLayout {
        &self.material_layout
    }
}

pub(crate) fn vertex_buffers<'a>(
    vertices: &'a [wgpu::VertexAttribute],
    instances: &'a [wgpu::VertexAttribute],
) -> [Option<VertexBufferLayout<'a>>; 2] {
    [
        Some(VertexBufferLayout {
            array_stride: VERTEX_STRIDE,
            step_mode: VertexStepMode::Vertex,
            attributes: vertices,
        }),
        Some(VertexBufferLayout {
            array_stride: DRAW_INSTANCE_STRIDE,
            step_mode: VertexStepMode::Instance,
            attributes: instances,
        }),
    ]
}

/// Creates a depth attachment sized to a viewport.
///
/// The depth buffer is not reused across viewport sizes: it must match the
/// colour target exactly, and a stale one is a validation error rather than a
/// subtle artefact, so it is cheaper to recreate than to track. The census
/// counts it as a render target while the returned texture lives.
///
/// # Errors
/// [`worldrunner_render_gpu::census::MemoryRefusal`] when the depth texture does not fit.
pub fn depth_texture(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    viewport: Viewport,
) -> Result<
    worldrunner_render_gpu::census::Tracked<Texture>,
    worldrunner_render_gpu::census::MemoryRefusal,
> {
    census.create_texture(
        device,
        "scene-depth",
        worldrunner_render_gpu::census::ResourceClass::RenderTarget,
        &TextureDescriptor {
            label: Some("scene-depth"),
            size: Extent3d {
                width: viewport.width,
                height: viewport.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
    )
}

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::ObjectTarget;
#[cfg(test)]
pub(crate) use test_hooks::build;
#[cfg(test)]
mod tests;

fn scene_shader(device: &Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(Cow::Borrowed(source)),
    })
}

fn color_targets(format: TextureFormat) -> [Option<ColorTargetState>; 1] {
    [Some(ColorTargetState {
        format,
        blend: None,
        write_mask: ColorWrites::ALL,
    })]
}

/// The override constants of the celestial programs: the sky lighting values for `options` and
/// `lighting`, and the mirrored raster for a clockwise frame.
pub(crate) fn celestial_constants(
    raster: crate::sky::lighting::Raster,
    lighting: worldrunner_render_plan::SceneCelestialLighting,
) -> Vec<(&'static str, f64)> {
    let mut constants = crate::sky::lighting::constants(raster.options, lighting);
    specular::raster_constants(&mut constants, raster.front_face);
    constants
}
pub(crate) fn celestial_source(
    composition: crate::sky::lighting::Composition,
    lighting: worldrunner_render_plan::SceneCelestialLighting,
    anchored: bool,
) -> String {
    let source = DepthMode::Independent
        .vertex_source(ENVIRONMENT_WGSL)
        .anchored(
            "renderer::celestial_source",
            1,
            "@location(0) world_position: vec3<f32>,",
            "@location(0) @interpolate(perspective, sample) world_position: vec3<f32>,",
        );
    let source = crate::sky::lighting::composition_source(source, composition);
    let source = crate::sky::lighting::source(source, lighting);
    let vertex = if anchored {
        crate::sky::meshes::VERTEX.anchored(
            "renderer::celestial_source",
            1,
            "instance.model_column_3.xyz+frame.camera_position.xyz",
            "instance.model_column_3.xyz",
        )
    } else {
        crate::sky::meshes::VERTEX.to_owned()
    };
    format!("{source}\n{vertex}")
}

fn source_targets(source: &str, format: TextureFormat) -> Vec<Option<ColorTargetState>> {
    let mut targets = base_source_targets(source, format);
    targets.extend(
        crate::scene_metadata::receiver::source_formats(source)
            .into_iter()
            .map(|format| {
                Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })
            }),
    );
    targets
}

fn base_source_targets(source: &str, format: TextureFormat) -> Vec<Option<ColorTargetState>> {
    if source.contains(crate::velocity::MARKER) {
        let reflection = source.contains("struct ReflectionOutput");
        let mut targets = if reflection {
            vec![color_targets(format)[0].clone(); 3]
        } else {
            color_targets(format).to_vec()
        };
        targets.push(Some(ColorTargetState {
            format: worldrunner_render_post::VELOCITY_FORMAT,
            blend: None,
            write_mask: ColorWrites::ALL,
        }));
        targets
    } else if source.contains("struct ReflectionOutput") {
        vec![color_targets(format)[0].clone(); 3]
    } else if source.contains(crate::scene_metadata::MERGED_MARKER) {
        vec![color_targets(format)[0].clone(); 2]
    } else {
        color_targets(format).to_vec()
    }
}
