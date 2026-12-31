use super::lighting_inputs::{InputKey, InputResources, LightingInputs};
use super::{Deferred, DeferredRoute, Targets};
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentView, FrameError, PassDeclaration, PassEntry, PassSlot,
    ResourceRef,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    BorrowedGeometry, Import, ImportTable, Keepalive, PipelineDraw, PreparedPipeline, PreparedSet,
    TargetSignature, VertexLayoutSpec,
};
use worldrunner_render_program::state::{
    ColorState, DepthState, RasterState, RenderState, StencilState as ProgramStencilState,
};

#[derive(Debug)]
pub(super) struct Lighting {
    size: [u32; 2],
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    samples: u32,
    copy: Option<(wgpu::RenderPipeline, wgpu::BindGroup)>,
    prepared: PreparedPipeline,
    layout: VertexLayoutSpec,
    inputs: InputResources,
    key: LightingKey,
}

#[derive(Debug, PartialEq)]
struct LightingKey {
    inputs: InputKey,
    sampled: wgpu::Texture,
    resource: ResourceRef,
    colors: Vec<wgpu::Texture>,
    alias: bool,
}

impl LightingKey {
    fn matches(&self, other: &Self) -> bool {
        self == other
    }
}

#[derive(Clone, Copy)]
struct PassFormats {
    color: wgpu::TextureFormat,
    depth: wgpu::TextureFormat,
    samples: u32,
}

/// The Opaque attachments lighting draws into, and whether that depth is the sampled texture.
pub(super) struct LightingAttachments {
    pub(super) color: AttachmentDeclaration,
    pub(super) depth: AttachmentDeclaration,
    pub(super) alias: bool,
}

pub(super) fn lighting_attachments(
    passes: &[PassDeclaration],
    views: &[AttachmentView],
    borrowed: Option<&AttachmentView>,
) -> Result<LightingAttachments, FrameError> {
    let entry = PassEntry::new(PassSlot::Opaque);
    let Some(opaque) = passes.iter().find(|pass| pass.slot == PassSlot::Opaque) else {
        return Err(FrameError::MissingPass(entry));
    };
    let (Some(color), Some(depth)) = (&opaque.color, &opaque.depth) else {
        return Err(FrameError::AttachmentContract(entry));
    };
    let Some(source) = borrowed else {
        return Ok(LightingAttachments {
            color: color.clone(),
            depth: depth.clone(),
            alias: false,
        });
    };
    let opaque_view = views
        .iter()
        .find(|view| view.resource() == depth.resource)
        .ok_or(FrameError::AttachmentView(depth.resource))?;
    if opaque_view.format() != depth.format
        || opaque_view.size() != depth.size
        || opaque_view.texture().sample_count() != depth.samples
    {
        return Err(FrameError::AttachmentContract(entry));
    }
    let alias = source.texture() == opaque_view.texture();
    if alias
        && (source.resource().mip != opaque_view.resource().mip
            || source.resource().layer != opaque_view.resource().layer)
    {
        return Err(FrameError::AttachmentView(depth.resource));
    }
    Ok(LightingAttachments {
        color: color.clone(),
        depth: depth.clone(),
        alias,
    })
}

fn lighting_targets(
    deferred: &Deferred,
) -> Result<parking_lot::RwLockReadGuard<'_, Option<Targets>>, ProgramError> {
    let targets = deferred.targets.read();
    if targets.is_none() {
        return Err(ProgramError::AuthoredFrame(
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred lighting",
                reason: format!(
                    "route with targets {:?} has no G-buffer allocation for lighting",
                    deferred.route.formats()
                ),
            },
        ));
    }
    Ok(targets)
}

impl super::super::SceneGpu {
    fn reuse_lighting(
        cache: Option<&Lighting>,
        size: [u32; 2],
        formats: PassFormats,
        key: &LightingKey,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        inputs: &LightingInputs,
    ) -> bool {
        let Some(ready) = cache else {
            return false;
        };
        if !ready.matches(size, formats.color, formats.depth, formats.samples)
            || !ready.key.matches(key)
        {
            return false;
        }
        ready.inputs.write(authority, inputs);
        true
    }

    pub(crate) fn prepare_deferred_lighting(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
        (color, depth, samples): (wgpu::TextureFormat, wgpu::TextureFormat, u32),
        inputs: &LightingInputs,
        context: &worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), ProgramError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        let Some(route_stage) = &deferred.route.lighting else {
            return Ok(());
        };
        let formats = PassFormats {
            color,
            depth,
            samples,
        };
        let (source, alias) = lighting_source(context).map_err(ProgramError::AuthoredFrame)?;
        let target_guard = lighting_targets(deferred)?;
        let targets = target_guard.as_ref().expect("validated lighting targets");
        let mut cache = deferred.lighting.write();
        let authority = self.objects.authority();
        let key = lighting_key(inputs, &source, targets, alias);
        if Self::reuse_lighting(
            cache.as_ref(),
            targets.size,
            formats,
            &key,
            authority,
            inputs,
        ) {
            return Ok(());
        }
        let device = pipelines.object_context().device();
        let resources = match cache.take() {
            Some(stale) => stale.inputs,
            None => InputResources::new(device, &self.instances.census, authority)?,
        };
        resources.write(authority, inputs);
        let build = build_lighting(
            self,
            (deferred, route_stage),
            pipelines,
            (targets, &source),
            formats,
            (&resources, inputs, alias),
        )?;
        store_lighting(&mut cache, targets.size, formats, resources, key, build);
        Ok(())
    }

    /// The matrices uniform the prepared lighting pass imports.
    #[cfg(test)]
    pub(crate) fn deferred_shadow_matrices(&self) -> Option<wgpu::Buffer> {
        let deferred = self.deferred.as_ref()?;
        let cache = deferred.lighting.read();
        cache
            .as_ref()
            .map(|lighting| lighting.inputs.matrices().clone())
    }

    pub(crate) fn draw_deferred_lighting(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let deferred = self.deferred.as_ref().ok_or_else(|| {
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred lighting",
                reason: "deferred route is absent".to_owned(),
            }
        })?;
        let cache = deferred.lighting.read();
        let lighting = cache.as_ref().ok_or_else(|| {
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred lighting",
                reason: "prepared lighting is absent".to_owned(),
            }
        })?;
        if lighting.depth_format.has_stencil_aspect() {
            pass.set_stencil_reference(crate::renderer::depth::DEFERRED_STENCIL);
        }
        if let Some((pipeline, group)) = &lighting.copy {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        lighting.prepared.bind(pass);
        lighting
            .prepared
            .draw_borrowed(
                pass,
                &lighting.layout,
                &[],
                BorrowedGeometry::Vertices { first: 0, count: 3 },
                0..1,
            )
            .map_err(super::super::object_runtime::recording_error(
                "deferred lighting",
            ))
    }
}

fn store_lighting(
    cache: &mut Option<Lighting>,
    size: [u32; 2],
    formats: PassFormats,
    inputs: InputResources,
    key: LightingKey,
    build: LightingBuild,
) {
    *cache = Some(Lighting {
        size,
        color_format: formats.color,
        depth_format: formats.depth,
        samples: formats.samples,
        copy: build.copy,
        prepared: build.prepared,
        layout: build.layout,
        inputs,
        key,
    });
}

struct LightingBuild {
    copy: Option<(wgpu::RenderPipeline, wgpu::BindGroup)>,
    prepared: PreparedPipeline,
    layout: VertexLayoutSpec,
}

fn build_lighting(
    scene: &super::super::SceneGpu,
    (deferred, route_stage): (&Deferred, &super::LightingStage),
    pipelines: &crate::renderer::ScenePipelines,
    (targets, source): (&Targets, &worldrunner_render_post::AttachmentView),
    formats: PassFormats,
    (resources, inputs, alias): (&InputResources, &LightingInputs, bool),
) -> Result<LightingBuild, ProgramError> {
    let copy = (!alias).then(|| {
        depth_copy(
            pipelines.object_context().device(),
            source,
            formats.color,
            formats.depth,
            formats.samples,
        )
    });
    let (prepared, layout) = prepare_program(
        scene,
        (deferred, route_stage),
        pipelines,
        (targets, source),
        formats,
        (resources, inputs),
    )?;
    Ok(LightingBuild {
        copy,
        prepared,
        layout,
    })
}

fn lighting_source(
    context: &worldrunner_render_post::PrepareContext<'_>,
) -> Result<(worldrunner_render_post::AttachmentView, bool), worldrunner_render_post::FrameError> {
    let gbuffer_entry =
        worldrunner_render_post::PassEntry::new(worldrunner_render_post::PassSlot::DeferredGbuffer);
    let lighting_entry = worldrunner_render_post::PassEntry::new(
        worldrunner_render_post::PassSlot::DeferredLighting,
    );
    let gbuffer = context.pass(gbuffer_entry)?.depth.as_ref().ok_or(
        worldrunner_render_post::FrameError::AttachmentContract(gbuffer_entry),
    )?;
    let lighting = context.pass(lighting_entry)?.depth.as_ref().ok_or(
        worldrunner_render_post::FrameError::AttachmentContract(lighting_entry),
    )?;
    let source = context.resource(gbuffer.resource)?;
    let destination = context.resource(lighting.resource)?;
    let alias = source.texture() == destination.texture();
    if alias != lighting.read_only {
        return Err(worldrunner_render_post::FrameError::AttachmentContract(
            lighting_entry,
        ));
    }
    Ok((source.clone(), alias))
}

fn lighting_key(
    inputs: &LightingInputs,
    source: &worldrunner_render_post::AttachmentView,
    targets: &Targets,
    alias: bool,
) -> LightingKey {
    LightingKey {
        inputs: inputs.key(),
        sampled: source.texture().clone(),
        resource: source.resource(),
        colors: targets
            .colors
            .iter()
            .map(|(_, texture)| (**texture).clone())
            .collect(),
        alias,
    }
}

impl Lighting {
    fn matches(
        &self,
        size: [u32; 2],
        color: wgpu::TextureFormat,
        depth: wgpu::TextureFormat,
        samples: u32,
    ) -> bool {
        self.size == size
            && self.color_format == color
            && self.depth_format == depth
            && self.samples == samples
    }
}

fn lighting_render_state(reused_prefix: bool) -> RenderState {
    let stencil = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Equal,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Keep,
    };
    RenderState {
        raster: RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        },
        depth: Some(DepthState {
            test: if reused_prefix {
                wgpu::CompareFunction::Always
            } else {
                wgpu::CompareFunction::Greater
            },
            write: false,
            bias: wgpu::DepthBiasState::default(),
        }),
        colors: vec![Some(ColorState {
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })],
        stencil: reused_prefix.then_some(ProgramStencilState {
            ops: wgpu::StencilState {
                front: stencil,
                back: stencil,
                read_mask: 2,
                write_mask: 0,
            },
            reference: crate::renderer::depth::DEFERRED_STENCIL,
        }),
    }
}

fn prepare_program(
    scene: &super::super::SceneGpu,
    (deferred, route_stage): (&Deferred, &super::LightingStage),
    pipelines: &crate::renderer::ScenePipelines,
    (targets, source): (&Targets, &worldrunner_render_post::AttachmentView),
    formats: PassFormats,
    inputs: (&InputResources, &LightingInputs),
) -> Result<(PreparedPipeline, VertexLayoutSpec), ProgramError> {
    let PassFormats {
        color,
        depth,
        samples,
    } = formats;
    let context = pipelines.object_context();
    context.family().with_objects(
        crate::terrain::program::RuntimeTarget {
            device: context.device(),
            authority: scene.objects.authority(),
        },
        |runtime| {
            let vertex = vertex_stage(deferred.route.lighting_vertex.as_ref())?;
            let fragment = StageProgram::new(
                StageModule {
                    source: route_stage.source.clone(),
                    entry_point: route_stage.entry.into(),
                    kind: StageKind::Fragment,
                },
                StageDeclarations {
                    resources: route_stage.resources.clone(),
                    constants: Vec::new(),
                },
            )?;
            let program = runtime.graphics_program(&vertex, &fragment)?;
            let table = import_table(&deferred.route, targets, source, inputs);
            let owners: Vec<Keepalive> = vec![table.clone()];
            let set: PreparedSet = runtime.prepare_set(&program, 1, &table, owners.clone())?;
            let layout = VertexLayoutSpec::new(vec![]);
            let render_state = lighting_render_state(depth.has_stencil_aspect());
            let signature = TargetSignature::attachments(&[color], Some(depth), samples)?;
            let prepared = runtime.prepare_pipeline(
                &PipelineDraw {
                    program: &program,
                    state: &render_state,
                    layout: &layout,
                    bindings: &[],
                    imports: &[],
                    sets: &[&set],
                    owners: &owners,
                },
                signature,
            )?;
            Ok((prepared, layout))
        },
    )
}

/// The route's lighting vertex stage, or the engine's full-screen triangle.
fn vertex_stage(
    route: Option<&super::LightingStage>,
) -> Result<StageProgram, worldrunner_render_program::module::ModuleError> {
    let (source, entry, resources) = route.map_or_else(
        || {
            (
                StageSource::Wgsl(std::sync::Arc::from(FULLSCREEN_VERTEX)),
                "vs",
                ResourceLayout::new(vec![]),
            )
        },
        |stage| (stage.source.clone(), stage.entry, stage.resources.clone()),
    );
    StageProgram::new(
        StageModule {
            source,
            entry_point: entry.into(),
            kind: StageKind::Vertex,
        },
        StageDeclarations {
            resources,
            constants: Vec::new(),
        },
    )
}

fn import_table(
    route: &DeferredRoute,
    targets: &Targets,
    source: &worldrunner_render_post::AttachmentView,
    (resources, inputs): (&InputResources, &LightingInputs),
) -> std::sync::Arc<ImportTable> {
    let mut table = route.lighting_imports.clone();
    for ((name, _), (view, texture)) in route.targets.iter().zip(&targets.colors) {
        table.insert(Import::texture(
            EngineSemantic::named(format!("deferred.{name}")),
            (**texture).clone(),
            view.view().clone(),
        ));
    }
    table.insert(Import::texture(
        EngineSemantic::named("deferred.depth"),
        source.texture().clone(),
        source.sampled_view(),
    ));
    resources.import(&mut table, inputs);
    std::sync::Arc::new(table)
}

fn depth_copy(
    device: &wgpu::Device,
    source: &worldrunner_render_post::AttachmentView,
    color: wgpu::TextureFormat,
    depth: wgpu::TextureFormat,
    samples: u32,
) -> (wgpu::RenderPipeline, wgpu::BindGroup) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("deferred depth copy"),
        source: wgpu::ShaderSource::Wgsl(DEPTH_COPY_SHADER.into()),
    });
    let (bind_layout, group) = copy_group(device, source);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("deferred depth copy pipeline layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("deferred depth copy pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth,
            depth_write_enabled: Some(true),
            depth_compare: Some(if depth.has_stencil_aspect() {
                wgpu::CompareFunction::LessEqual
            } else {
                wgpu::CompareFunction::Always
            }),
            stencil: copy_stencil(depth),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color,
                blend: None,
                write_mask: wgpu::ColorWrites::empty(),
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, group)
}

fn copy_group(
    device: &wgpu::Device,
    source: &worldrunner_render_post::AttachmentView,
) -> (wgpu::BindGroupLayout, wgpu::BindGroup) {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("deferred depth copy layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    let view = source.sampled_view();
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("deferred depth copy group"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    (layout, group)
}

fn copy_stencil(depth: wgpu::TextureFormat) -> wgpu::StencilState {
    if !depth.has_stencil_aspect() {
        return wgpu::StencilState::default();
    }
    let face = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Always,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Replace,
    };
    wgpu::StencilState {
        front: face,
        back: face,
        read_mask: 0,
        write_mask: crate::renderer::depth::DEFERRED_STENCIL,
    }
}

const FULLSCREEN_VERTEX: &str = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 1.0, 1.0); }";
const DEPTH_COPY_SHADER: &str = "@group(0) @binding(0) var depth: texture_depth_2d; @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 0.0, 1.0); } @fragment fn fs(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 { let value = textureLoad(depth, vec2<i32>(at.xy), 0); if value >= 1.0 { discard; } return value; }";

#[cfg(test)]
mod tests {
    use super::*;

    fn depth_texture(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lighting key depth"),
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    #[test]
    fn frame_depth_lighting_key_tracks_source() {
        let _session = crate::test_support::SceneTestSession::acquire();
        let context =
            crate::device::GpuContext::shared_for_test_with_features(wgpu::Features::empty())
                .expect("lighting key GPU");
        let first = depth_texture(context.device());
        let second = depth_texture(context.device());
        let color = depth_texture(context.device());
        let key = |sampled: wgpu::Texture,
                   resource: worldrunner_render_post::ResourceRef,
                   colors: Vec<wgpu::Texture>,
                   alias: bool| LightingKey {
            inputs: InputKey::default(),
            sampled,
            resource,
            colors,
            alias,
        };
        let resource = worldrunner_render_post::ResourceRef::new("scene depth");
        let original = key(first, resource, vec![color.clone()], false);
        assert!(
            !original.matches(&key(second, resource, vec![color.clone()], false)),
            "lighting key must include sampled depth texture"
        );
        assert!(
            !original.matches(&key(
                original.sampled.clone(),
                worldrunner_render_post::ResourceRef::new("other depth"),
                vec![color.clone()],
                false,
            )),
            "lighting key must include the sampled resource"
        );
        assert!(
            !original.matches(&key(
                original.sampled.clone(),
                resource,
                vec![depth_texture(context.device())],
                false,
            )),
            "lighting key must include colour textures"
        );
        assert!(
            !original.matches(&key(
                original.sampled.clone(),
                resource,
                vec![color.clone()],
                true
            )),
            "lighting key must include the alias decision"
        );
        assert!(
            original.matches(&key(original.sampled.clone(), resource, vec![color], false)),
            "same lighting source should hit"
        );
    }
}
