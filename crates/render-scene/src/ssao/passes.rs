use crate::compositor::forward_order::forward_position;
use crate::compositor::pass_plan::{OpaqueRouting, PassPlanMut};
use crate::frame::metadata::FrameProduct;
use worldrunner_render_gpu::submission::SubmissionAuthority;
#[path = "kernels.rs"]
mod kernels;
#[path = "scalable.rs"]
mod scalable;
use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, FeaturePass, FrameError, PassDeclaration, PassEntry,
    PassSlot, PreparedFeature, ResourceRef,
};

pub(crate) fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screen space target"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

pub(crate) fn pipeline(device: &wgpu::Device, shader: &str) -> wgpu::RenderPipeline {
    pipeline_format(device, shader, wgpu::TextureFormat::R32Float)
}

pub(super) fn pipeline_format(
    device: &wgpu::Device,
    shader: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let source = format!("{}\n{shader}", include_str!("fullscreen.wgsl"));
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("screen space"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("screen space"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_screen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(super) fn group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    uniform: Option<&wgpu::Buffer>,
    textures: &[&wgpu::Texture],
) -> wgpu::BindGroup {
    let views: Vec<_> = textures
        .iter()
        .map(|texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                aspect: if texture.format().has_depth_aspect() {
                    wgpu::TextureAspect::DepthOnly
                } else {
                    wgpu::TextureAspect::All
                },
                ..Default::default()
            })
        })
        .collect();
    let mut entries = Vec::new();
    if let Some(uniform) = uniform {
        entries.push(wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        });
    }
    for (index, view) in views.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: u32::try_from(index + 1).expect("bounded bindings"),
            resource: wgpu::BindingResource::TextureView(view),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("screen inputs"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

#[derive(Clone, Debug)]
struct ScreenPass {
    slot: PassSlot,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    target: wgpu::Texture,
    reads: Vec<ResourceRef>,
}
#[derive(Clone, Debug)]
pub(crate) struct ScreenPasses {
    stages: Vec<ScreenPass>,
    /// The ambient occlusion receivers sample: the last filter stage's target when the frame
    /// computes occlusion, otherwise the constant [`neutral_occlusion`] texture.
    pub filtered: wgpu::Texture,
    /// Whether every frame runs every stage. Otherwise only level 0 of the depth hierarchy
    /// runs, plus the stages whose products another feature of the frame declares it reads.
    computes_occlusion: bool,
    /// The view of the last filter stage's target that every frame lends the game's features,
    /// made once with the target so lending it creates nothing.
    occlusion_view: wgpu::TextureView,
}

/// A 1x1 texture of 1.0, bound where receivers expect ambient occlusion in frames that compute
/// none. Receivers clamp their load into the texture, so every one reads 1.0, which is what the
/// neutral kernel (zero intensity) and its box filter write at every covered pixel. Only
/// uncovered pixels, which no receiver reads, can come out one ulp below 1.0 from the division.
pub(crate) fn neutral_occlusion(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("neutral ambient occlusion"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    authority.write_texture(
        texture.as_image_copy(),
        &1.0f32.to_le_bytes(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: None,
        },
        texture.size(),
    );
    texture
}
fn level(index: u32) -> ResourceRef {
    FrameProduct::linear_depth(index).resource()
}

/// The filtered ambient occlusion: the product of the last filter stage, which receivers sample.
pub(crate) fn occlusion_resource() -> ResourceRef {
    ResourceRef::new("ambient occlusion")
}
impl ScreenPasses {
    pub(crate) fn rebind_depth(
        &mut self,
        device: &wgpu::Device,
        uniform: &wgpu::Buffer,
        depth: &wgpu::Texture,
        resource: ResourceRef,
    ) {
        let base = &mut self.stages[0];
        base.group = group(device, &base.pipeline, Some(uniform), &[depth]);
        base.reads = vec![resource];
    }

    pub(crate) fn textures(&self) -> Vec<&wgpu::Texture> {
        self.stages.iter().map(|stage| &stage.target).collect()
    }

    /// The roles of the stages and what each reads, which decide the passes they schedule.
    pub(crate) fn schedule_shape(&self) -> Vec<(PassSlot, Vec<ResourceRef>)> {
        self.stages
            .iter()
            .map(|stage| (stage.slot, stage.reads.clone()))
            .collect()
    }

    pub(crate) fn schedule_metadata(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<FeatureDeclaration, FrameError> {
        Ok(FeatureDeclaration {
            passes: vec![Self::schedule_stage(&self.stages[0], passes, views)?],
            effects: vec![],
        })
    }

    fn schedule_stage(
        stage: &ScreenPass,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<FeaturePass, FrameError> {
        let resource = Self::stage_resource(stage);
        let view = AttachmentView::new(resource, &stage.target)?;
        let mut pass = PassDeclaration::new(stage.slot);
        pass.color = Some(crate::compositor::attachment(resource, &view, false));
        passes.push(pass);
        views.push(view);
        let mut feature = FeaturePass::new(stage.slot);
        feature.color_format = Some(stage.target.format());
        feature.reads.clone_from(&stage.reads);
        Ok(feature)
    }

    /// Adds to `declaration` the stages past level 0 that produce what `reads` names, with the
    /// stages those read in turn, when the frame does not run every stage anyway. A read no
    /// stage produces is left to frame validation, which names the missing product.
    fn schedule_reads(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
        reads: impl IntoIterator<Item = ResourceRef>,
    ) -> Result<(), FrameError> {
        if self.computes_occlusion {
            return Ok(());
        }
        let mut needed: std::collections::BTreeSet<_> = reads.into_iter().collect();
        let mut run = vec![false; self.stages.len()];
        // Every stage reads only earlier stages, so one reverse walk closes the set.
        for (index, stage) in self.stages.iter().enumerate().skip(1).rev() {
            if needed.contains(&Self::stage_resource(stage)) {
                run[index] = true;
                needed.extend(stage.reads.iter().copied());
            }
        }
        for (stage, _) in self.stages.iter().zip(run).filter(|(_, run)| *run) {
            declaration
                .passes
                .push(Self::schedule_stage(stage, passes, views)?);
        }
        Ok(())
    }

    /// The target of the last filter stage, which holds the computed occlusion whether or not
    /// receivers sample it.
    pub(crate) fn occlusion(&self) -> &wgpu::Texture {
        &self.stages.last().expect("the filter stages exist").target
    }

    /// The computed occlusion, as the game's features sample it.
    pub(crate) fn lend_occlusion(&self) -> crate::compositor::FrameOcclusion {
        let texture = self.occlusion();
        crate::compositor::FrameOcclusion {
            texture: texture.clone(),
            view: self.occlusion_view.clone(),
            depth: super::receiver::occlusion_depth(texture.format()),
            stock_receivers: self.computes_occlusion,
        }
    }

    pub(crate) fn depth_levels(&self) -> Vec<&wgpu::Texture> {
        self.stages
            .iter()
            .filter(|stage| matches!(stage.slot, PassSlot::DepthPyramid(_)))
            .map(|stage| &stage.target)
            .collect()
    }

    /// Whether receivers sample computed occlusion, so that every frame runs the kernel, the
    /// filter and the whole depth hierarchy. Without it a frame runs level 0 of the hierarchy and
    /// only the further stages its features declare reads of.
    pub(crate) const fn computes_occlusion(&self) -> bool {
        self.computes_occlusion
    }

    /// The stages for `settings`. With `neutral` (see [`neutral_occlusion`]) no receiver samples
    /// a computed occlusion and `neutral` stands in for the filtered occlusion. The stages still
    /// exist, so a feature that declares a read of a depth level or of the occlusion gets it, but
    /// a frame runs only level 0, the input shadow depth fitting reduces, and what is read.
    pub fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        uniform: &wgpu::Buffer,
        depth: &wgpu::Texture,
        normals: &wgpu::Texture,
        settings: worldrunner_render_plan::SceneSsao,
        neutral: Option<wgpu::Texture>,
    ) -> Self {
        let mut stages: Vec<ScreenPass> = Vec::new();
        let mut extent = size;
        let mut index = 0;
        loop {
            let target = texture(device, extent, wgpu::TextureFormat::R32Float);
            let (shader, input, parameter, reads) = if index == 0 {
                (
                    include_str!("linear.wgsl"),
                    depth,
                    Some(uniform),
                    vec![FrameProduct::prepass_depth().resource()],
                )
            } else {
                (
                    include_str!("reduce.wgsl"),
                    &stages.last().expect("base depth exists").target,
                    None,
                    vec![level(index - 1)],
                )
            };
            let pipeline = pipeline(device, shader);
            let group = group(device, &pipeline, parameter, &[input]);
            stages.push(ScreenPass {
                slot: PassSlot::DepthPyramid(index),
                pipeline,
                group,
                target,
                reads,
            });
            if extent == [1, 1] {
                break;
            }
            extent = [extent[0].div_ceil(2), extent[1].div_ceil(2)];
            index += 1;
        }
        let computed = kernels::append(device, size, uniform, normals, settings, &mut stages);
        let occlusion_view = stages
            .last()
            .expect("the filter stages exist")
            .target
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            stages,
            computes_occlusion: neutral.is_none(),
            filtered: neutral.unwrap_or(computed),
            occlusion_view,
        }
    }
    fn stage_resource(stage: &ScreenPass) -> ResourceRef {
        if let PassSlot::OcclusionMetadata(index) = stage.slot
            && stage.target.format() == wgpu::TextureFormat::R32Float
        {
            return FrameProduct::averaged_depth(index).resource();
        }
        Self::resource(stage.slot)
    }
    fn resource(slot: PassSlot) -> ResourceRef {
        match slot {
            PassSlot::DepthPyramid(index) => level(index),
            PassSlot::OcclusionMetadata(index) => {
                FrameProduct::occlusion_metadata(index).resource()
            }
            PassSlot::SsaoBlurHorizontal => ResourceRef::new("horizontal ambient occlusion"),
            PassSlot::Ssao => ResourceRef::new("raw ambient occlusion"),
            PassSlot::SsaoBlur => occlusion_resource(),
            _ => unreachable!("screen slot"),
        }
    }
    /// Declares every stage when the frame computes occlusion, otherwise level 0 alone; the
    /// stages other features read follow from [`schedule_declared_reads`].
    pub fn schedule(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<FeatureDeclaration, FrameError> {
        if !self.computes_occlusion {
            return self.schedule_metadata(passes, views);
        }
        let mut declaration = FeatureDeclaration {
            passes: Vec::new(),
            effects: vec!["SSAO"],
        };
        for stage in &self.stages {
            declaration
                .passes
                .push(Self::schedule_stage(stage, passes, views)?);
        }
        Ok(declaration)
    }
}

/// Adds to `screen`, the declaration of the frame's screen feature, the stages that the
/// declarations in `others` read: the caller's, reflections', the snapshots' and the retained
/// features'. Call it once every other feature of the frame has planned.
pub(crate) fn schedule_declared_reads<'a>(
    ssao: &crate::scene_metadata::SceneMetadata,
    plan: PassPlanMut<'_>,
    screen: &mut FeatureDeclaration,
    others: impl IntoIterator<Item = &'a FeatureDeclaration>,
) -> Result<(), FrameError> {
    let reads: Vec<_> = others
        .into_iter()
        .flat_map(|declaration| &declaration.passes)
        .flat_map(|pass| pass.reads.iter().copied())
        .collect();
    let PassPlanMut { passes, views } = plan;
    ssao.passes.schedule_reads(passes, views, screen, reads)
}

pub(crate) struct ScreenFeature<'a> {
    pub ssao: &'a crate::scene_metadata::SceneMetadata,
    /// The reflection material texture the prepass also writes when reflections are installed.
    pub material: Option<&'a wgpu::Texture>,
    pub frame: crate::frame::FrameUniform,
}
impl<'a> ScreenFeature<'a> {
    /// The screen feature for installed SSAO metadata. Installed reflections add their material
    /// texture to the prepass.
    pub(crate) fn installed(
        ssao: Option<&'a crate::scene_metadata::SceneMetadata>,
        ssr: Option<&'a crate::ssr::Ssr>,
        frame: &crate::frame::FrameUniform,
    ) -> Option<Self> {
        ssao.map(|ssao| Self {
            ssao,
            material: ssr.map(crate::ssr::Ssr::material_target),
            frame: *frame,
        })
    }
}
const _: () = worldrunner_render_post::assert_send_sync::<ScreenFeature<'static>>();
impl PreparedFeature for ScreenFeature<'_> {
    fn prepare(
        &mut self,
        _: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), FrameError> {
        Ok(())
    }
    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        self.ssao.upload(context, &self.frame);
    }
    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        #[cfg(test)]
        crate::scene_metadata::record_pass(context.slot);
        let stage = self
            .ssao
            .passes
            .stages
            .iter()
            .find(|stage| stage.slot == context.slot)
            .expect("declared screen slot");
        pass.set_pipeline(&stage.pipeline);
        pass.set_bind_group(0, &stage.group, &[]);
        pass.draw(0..3, 0..1);
        worldrunner_render_post::DrawRecord::none()
    }
}

/// Declares the depth and normal prepass. With a `material` texture the prepass also writes the
/// reflection material as a second colour output, from the same draw.
pub(crate) fn prepass(
    ssao: &crate::scene_metadata::SceneMetadata,
    material: Option<&wgpu::Texture>,
    passes: &mut Vec<PassDeclaration>,
    views: &mut Vec<AttachmentView>,
) -> Result<(), FrameError> {
    let normals = FrameProduct::normals().attachment(&ssao.normals)?;
    let depth = AttachmentView::new(ssao.depth_resource(), &ssao.depth)?;
    let mut pass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    pass.color = Some(crate::compositor::attachment(
        normals.resource(),
        &normals,
        false,
    ));
    // Uncovered normals have alpha zero, including sky pixels.
    pass.color.as_mut().expect("normals").load =
        worldrunner_render_post::AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT);
    pass.depth = Some(crate::compositor::attachment(
        depth.resource(),
        &depth,
        true,
    ));
    views.push(normals);
    if let Some(existing) = views
        .iter()
        .find(|view| view.resource() == depth.resource())
    {
        assert_eq!(existing.texture(), depth.texture());
    } else {
        views.push(depth);
    }
    if let Some(texture) = material {
        let material = FrameProduct::material().attachment(texture)?;
        pass.additional_colors.push(crate::compositor::attachment(
            material.resource(),
            &material,
            false,
        ));
        views.push(material);
    }
    if let Some(receiver) = &ssao.receiver {
        receiver.attach(&mut pass, views)?;
    }
    passes.push(pass);
    Ok(())
}

pub(crate) fn geometry_declaration(
    declaration: &mut FeatureDeclaration,
    screen: &crate::scene_metadata::SceneMetadata,
) {
    let mut prepass = FeaturePass::new(PassSlot::DepthNormalPrepass);
    prepass.color_format = Some(wgpu::TextureFormat::Rgba16Float);
    prepass.depth_format = Some(screen.depth.format());
    if screen.geometry.merged.is_some() {
        prepass
            .additional_color_formats
            .push(wgpu::TextureFormat::Rgba16Float);
    }
    if let Some(receiver) = &screen.receiver {
        prepass
            .additional_color_formats
            .extend(receiver.layout.formats());
    }
    declaration.passes.push(prepass);
    if screen.passes.computes_occlusion() {
        declaration
            .passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .expect("opaque feature")
            .reads
            .push(occlusion_resource());
    }
}

fn validate_opaque_extent(opaque: &OpaqueRouting<'_>, size: [u32; 2]) -> Result<(), FrameError> {
    let extent_error = FrameError::SsaoSettings("prepass and opaque render extents must match");
    let source = match opaque.select() {
        // Preserve the metadata diagnostic for a missing opaque color source.
        Err(FrameError::MissingPass(entry)) if entry == PassEntry::new(PassSlot::Opaque) => {
            return Err(extent_error);
        }
        result => result?,
    };
    if source
        .pass
        .color
        .as_ref()
        .is_none_or(|color| color.size != size)
    {
        return Err(extent_error);
    }
    Ok(())
}

#[test]
fn metadata_extent_follows_the_stock_target_even_if_only_the_auxiliary_matches() {
    use worldrunner_render_post::{AttachmentDeclaration, AttachmentLoad};
    let pass = |occurrence, size| {
        let mut opaque = PassDeclaration::nth(PassSlot::Opaque, occurrence);
        opaque.color = Some(AttachmentDeclaration {
            resource: ResourceRef::new(if occurrence == 0 {
                "scene"
            } else {
                "auxiliary"
            }),
            format: wgpu::TextureFormat::Rgba16Float,
            size,
            samples: 1,
            load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
            read_only: false,
        });
        opaque
    };
    let passes = [pass(1, [8, 4]), pass(0, [16, 8])];
    for mesh_alpha in [None, Some(false)] {
        let opaque = OpaqueRouting::new(&passes, mesh_alpha);
        assert_eq!(
            validate_opaque_extent(&opaque, [8, 4]),
            Err(FrameError::SsaoSettings(
                "prepass and opaque render extents must match"
            ))
        );
        validate_opaque_extent(&opaque, [16, 8]).unwrap();
    }
}

impl ScreenFeature<'_> {
    pub(crate) fn schedule(
        &self,
        opaque: &OpaqueRouting<'_>,
        plan: PassPlanMut<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let ssao = self.ssao;
        validate_opaque_extent(opaque, ssao.size)?;
        let PassPlanMut { passes, views } = plan;
        let mut screen_passes = Vec::new();
        crate::ssao::passes::prepass(ssao, self.material, &mut screen_passes, views)?;
        let declaration = ssao.passes.schedule(&mut screen_passes, views)?;
        let anchor = forward_position(PassSlot::DepthNormalPrepass);
        let insertion = passes
            .iter()
            .position(|pass| {
                forward_position(pass.slot)
                    .is_some_and(|position| anchor.is_some_and(|anchor| position >= anchor))
            })
            .unwrap_or(passes.len());
        passes.splice(insertion..insertion, screen_passes);

        Ok(declaration)
    }
}

#[cfg(test)]
#[path = "reference_tests.rs"]
mod reference_tests;

#[cfg(test)]
#[path = "coarse_reference_tests.rs"]
mod coarse_reference_tests;

#[cfg(test)]
#[path = "scalable_tests.rs"]
mod scalable_tests;

#[cfg(test)]
#[path = "scalable_sampling_tests.rs"]
mod scalable_sampling_tests;

#[cfg(test)]
#[path = "depth_footprint_tests.rs"]
mod depth_footprint_tests;
#[cfg(test)]
mod test_hooks;
