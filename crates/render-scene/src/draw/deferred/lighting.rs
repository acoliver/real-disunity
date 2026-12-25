use super::lighting_inputs::{InputKey, InputResources, LightingInputs};
use super::{Deferred, DeferredRoute, Targets};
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
    depth_copy_pipeline: wgpu::RenderPipeline,
    depth_copy_group: wgpu::BindGroup,
    prepared: PreparedPipeline,
    layout: VertexLayoutSpec,
    inputs: InputResources,
    key: InputKey,
}

#[derive(Clone, Copy)]
struct PassFormats {
    color: wgpu::TextureFormat,
    depth: wgpu::TextureFormat,
    samples: u32,
}

impl super::super::SceneGpu {
    pub(crate) fn prepare_deferred_lighting(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        samples: u32,
        inputs: &LightingInputs,
    ) -> Result<(), ProgramError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        let Some(route_stage) = &deferred.route.lighting else {
            return Ok(());
        };
        let targets = deferred.targets.read();
        let targets = targets.as_ref().ok_or_else(|| {
            ProgramError::AuthoredFrame(worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred lighting",
                reason: format!(
                    "route with targets {:?} has no G-buffer allocation for lighting",
                    deferred.route.formats()
                ),
            })
        })?;
        let mut cache = deferred.lighting.write();
        let authority = self.objects.authority();
        let key = inputs.key();
        if let Some(ready) = cache.as_ref()
            && ready.matches(targets.size, color_format, depth_format, samples)
            && ready.key == key
        {
            ready.inputs.write(authority, inputs);
            return Ok(());
        }
        let device = pipelines.object_context().device();
        let resources = match cache.take() {
            Some(stale) => stale.inputs,
            None => InputResources::new(device, &self.instances.census, authority)?,
        };
        resources.write(authority, inputs);
        let formats = PassFormats {
            color: color_format,
            depth: depth_format,
            samples,
        };
        let (depth_copy_pipeline, depth_copy_group) =
            depth_copy(device, targets, color_format, depth_format, samples);
        let (prepared, layout) = prepare_program(
            self,
            (deferred, route_stage),
            pipelines,
            targets,
            formats,
            (&resources, inputs),
        )?;
        *cache = Some(Lighting {
            size: targets.size,
            color_format,
            depth_format,
            samples,
            depth_copy_pipeline,
            depth_copy_group,
            prepared,
            layout,
            inputs: resources,
            key,
        });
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
        pass.set_pipeline(&lighting.depth_copy_pipeline);
        pass.set_bind_group(0, &lighting.depth_copy_group, &[]);
        if lighting.depth_format.has_stencil_aspect() {
            pass.set_stencil_reference(2);
        }
        pass.draw(0..3, 0..1);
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
            reference: 2,
        }),
    }
}

fn prepare_program(
    scene: &super::super::SceneGpu,
    (deferred, route_stage): (&Deferred, &super::LightingStage),
    pipelines: &crate::renderer::ScenePipelines,
    targets: &Targets,
    formats: PassFormats,
    inputs: (&InputResources, &LightingInputs),
) -> Result<(PreparedPipeline, VertexLayoutSpec), ProgramError> {
    let PassFormats {
        color,
        depth,
        samples,
    } = formats;
    let context = pipelines.object_context();
    let depth_view = targets
        .depth
        .1
        .create_view(&wgpu::TextureViewDescriptor::default());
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
            let table = import_table(&deferred.route, targets, &depth_view, inputs);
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
    depth: &wgpu::TextureView,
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
        (*targets.depth.1).clone(),
        depth.clone(),
    ));
    resources.import(&mut table, inputs);
    std::sync::Arc::new(table)
}

fn depth_copy(
    device: &wgpu::Device,
    targets: &Targets,
    color: wgpu::TextureFormat,
    depth: wgpu::TextureFormat,
    samples: u32,
) -> (wgpu::RenderPipeline, wgpu::BindGroup) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("deferred depth copy"),
        source: wgpu::ShaderSource::Wgsl(DEPTH_COPY_SHADER.into()),
    });
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("deferred depth copy pipeline layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        immediate_size: 0,
    });
    let view = targets
        .depth
        .1
        .create_view(&wgpu::TextureViewDescriptor::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("deferred depth copy group"),
        layout: &bind_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    let stencil = if depth.has_stencil_aspect() {
        wgpu::StencilState {
            front: wgpu::StencilFaceState {
                compare: wgpu::CompareFunction::Always,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op: wgpu::StencilOperation::Replace,
            },
            back: wgpu::StencilFaceState {
                compare: wgpu::CompareFunction::Always,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op: wgpu::StencilOperation::Replace,
            },
            read_mask: 0,
            write_mask: 2,
        }
    } else {
        wgpu::StencilState::default()
    };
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
            stencil,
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

const FULLSCREEN_VERTEX: &str = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 1.0, 1.0); }";
const DEPTH_COPY_SHADER: &str = "@group(0) @binding(0) var depth: texture_depth_2d; @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 0.0, 1.0); } @fragment fn fs(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 { let value = textureLoad(depth, vec2<i32>(at.xy), 0); if value >= 1.0 { discard; } return value; }";
