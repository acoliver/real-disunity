use crate::scene_metadata::SceneMetadata;
use crate::shader::rewrite::ShaderRewrite;
use crate::shader::{ForwardSourceSet, ForwardSources};
use wgpu::util::DeviceExt;
use worldrunner_render_post::{
    AttachmentView, FrameConfig, FrameError, PassDeclaration, PassEntry, PassSlot, ResourceRef,
};

pub(crate) fn source(source: &str, terrain: bool) -> String {
    let source = lighting_source(source, terrain);
    let source = if terrain {
        source.anchored(
            "ssr::forward::source",
            1,
            "@fragment\nfn fs_terrain(input: TerrainVertexOutput) -> @location(0) vec4<f32>",
            "fn shaded_terrain(input: TerrainVertexOutput) -> vec4<f32>",
        ) + "\n@fragment fn fs_terrain(input: TerrainVertexOutput) -> ReflectionOutput { return reflection_output(shaded_terrain(input)); }"
    } else {
        source.anchored("ssr::forward::source", 1, "@fragment\nfn fs_relief_opaque(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> SceneSurfaceOutput",
            "fn shaded_opaque(input: VertexOutput, front_facing: bool) -> SceneSurfaceOutput")
            .anchored("ssr::forward::source", 1, "@fragment\nfn fs_relief_masked(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> SceneSurfaceOutput",
                "fn shaded_masked(input: VertexOutput, front_facing: bool) -> SceneSurfaceOutput")
            + "\n@fragment fn fs_relief_opaque(input: VertexOutput, @builtin(front_facing) front: bool) -> ReflectionOutput { let shaded = shaded_opaque(input, front); var out = reflection_output(shaded.colour); out.depth = shaded.depth; return out; }\n@fragment fn fs_relief_masked(input: VertexOutput, @builtin(front_facing) front: bool) -> ReflectionOutput { let shaded = shaded_masked(input, front); var out = reflection_output(shaded.colour); out.depth = shaded.depth; return out; }"
    };
    let source = if terrain {
        source
    } else {
        source.anchored("ssr::forward::source", 1, "@fragment\nfn fs_opaque(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32>", "fn stock_opaque(input: VertexOutput, front_facing: bool) -> vec4<f32>")
        .anchored("ssr::forward::source", 1, "@fragment\nfn fs_masked(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32>", "fn stock_masked(input: VertexOutput, front_facing: bool) -> vec4<f32>")
        + "\n@fragment fn fs_opaque(input: VertexOutput, @builtin(front_facing) front: bool) -> ReflectionStockOutput { return reflection_stock_output(stock_opaque(input,front)); }\n@fragment fn fs_masked(input: VertexOutput, @builtin(front_facing) front: bool) -> ReflectionStockOutput { return reflection_stock_output(stock_masked(input,front)); }"
    };
    format!(
        "{source}\n{}\n{}",
        include_str!("normal.wgsl"),
        if terrain {
            include_str!("forward.wgsl").to_owned()
        } else {
            include_str!("forward.wgsl")
                .anchored(
                    "ssr::forward::source",
                    1,
                    "struct ReflectionOutput {",
                    "struct ReflectionOutput { @builtin(frag_depth) depth: f32,",
                )
                .anchored(
                    "ssr::forward::source",
                    1,
                    "ReflectionOutput(color,",
                    "ReflectionOutput(0.0,color,",
                )
                + "\nstruct ReflectionStockOutput { @location(0) color: vec4<f32>, @location(1) environment: vec4<f32>, @location(2) factor: vec4<f32>, }\nfn reflection_stock_output(color:vec4<f32>) -> ReflectionStockOutput { let x=reflection_output(color); return ReflectionStockOutput(x.color,x.environment,x.factor); }"
        }
    )
}
pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    receiver_layout(device, worldrunner_render_plan::SceneSsaoReceiver::Nearest)
}
pub(crate) fn receiver_layout(
    device: &wgpu::Device,
    receiver: worldrunner_render_plan::SceneSsaoReceiver,
) -> wgpu::BindGroupLayout {
    let mut entries = Vec::new();
    for binding in 0..3 {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: binding != 0,
                },
                view_dimension: if binding == 1 {
                    wgpu::TextureViewDimension::Cube
                } else {
                    wgpu::TextureViewDimension::D2
                },
                multisampled: false,
            },
            count: None,
        });
    }
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 3,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    });
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    });
    if crate::ssao::receiver::gathers(receiver) {
        entries.push(crate::ssao::receiver::uniform_entry());
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("reflection environment"),
        entries: &entries,
    })
}
pub(crate) fn group(
    device: &wgpu::Device,
    screen: &SceneMetadata,
    views: &[wgpu::TextureView; 2],
    intensity: u32,
) -> wgpu::BindGroup {
    let ao = screen
        .passes
        .filtered
        .create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let mut entries: Vec<_> = [&ao, &views[0], &views[1]]
        .into_iter()
        .enumerate()
        .map(|(i, view)| wgpu::BindGroupEntry {
            binding: u32::try_from(i).expect("three textures"),
            resource: wgpu::BindingResource::TextureView(view),
        })
        .collect();
    entries.push(wgpu::BindGroupEntry {
        binding: 3,
        resource: wgpu::BindingResource::Sampler(&sampler),
    });
    let intensity = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("environment intensity"),
        contents: &[intensity, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    entries.push(wgpu::BindGroupEntry {
        binding: 4,
        resource: intensity.as_entire_binding(),
    });
    if crate::ssao::receiver::gathers(screen.settings.receiver) {
        entries.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: screen.uniform.as_entire_binding(),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("reflection environment"),
        layout: &receiver_layout(device, screen.settings.receiver),
        entries: &entries,
    })
}
/// The forward object and terrain sources over `base` shaders, writing the residual when asked.
pub(crate) fn velocity_sources(
    stock: ForwardSources<'_>,
    velocity: bool,
    application_ao: bool,
) -> ForwardSourceSet {
    let object = if velocity {
        crate::velocity::vertex_source(stock.object)
    } else {
        stock.object.to_owned()
    };
    let object = application_source(&crate::ssao::ambient_source(&object), false, application_ao);
    let terrain = application_source(
        &crate::ssao::ambient_source(stock.terrain),
        true,
        application_ao,
    );
    if velocity {
        ForwardSourceSet {
            object: crate::velocity::reflection_object_source(&object),
            terrain: crate::velocity::reflection_terrain_source(&terrain),
        }
    } else {
        ForwardSourceSet { object, terrain }
    }
}
pub(super) fn install(
    device: &wgpu::Device,
    config: FrameConfig,
    screen: &mut SceneMetadata,
    application_ao: bool,
    velocity: bool,
) -> [wgpu::TextureView; 2] {
    let maps = crate::water::receivers::empty_environment(device);
    let group = group(device, screen, &maps, 1_000_000);
    let sources = velocity_sources(ForwardSources::STOCK, velocity, application_ao);
    let pipelines = crate::renderer::ScenePipelines::with_screen_space(
        device,
        crate::renderer::SceneTarget {
            format: config.format,
            samples: config.samples,
        },
        &sources.object,
        &sources.terrain,
        None,
        Some(&layout(device)),
    );
    screen.geometry.forward = Some((pipelines, group));
    maps
}
pub(super) fn products(device: &wgpu::Device, config: FrameConfig) -> [wgpu::Texture; 2] {
    std::array::from_fn(|_| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forward reflection metadata"),
            size: wgpu::Extent3d {
                width: config.size[0],
                height: config.size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: config.samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | if cfg!(test) {
                    wgpu::TextureUsages::COPY_SRC
                } else {
                    wgpu::TextureUsages::empty()
                },
            view_formats: &[],
        })
    })
}
pub(crate) fn resources() -> [ResourceRef; 2] {
    [
        crate::frame::metadata::FrameProduct::forward_specular(1).resource(),
        crate::frame::metadata::FrameProduct::reflection_factor(1).resource(),
    ]
}
fn receiver_producer(
    passes: &[PassDeclaration],
    before_alpha: bool,
) -> Result<Option<usize>, FrameError> {
    let mut opaque = passes
        .iter()
        .enumerate()
        .filter(|(_, pass)| pass.slot == PassSlot::Opaque);
    if !before_alpha {
        return Ok(opaque.next().map(|(index, _)| index));
    }
    let stock = PassEntry::STOCK_MESH_ALPHA;
    let alpha = passes
        .iter()
        .find(|pass| pass.entry() == stock)
        .ok_or(FrameError::MissingPass(stock))?;
    let targets = |pass: &PassDeclaration| {
        (
            pass.color.as_ref().map(|color| color.resource),
            pass.depth.as_ref().map(|depth| depth.resource),
        )
    };
    let entry = PassEntry::new(PassSlot::Opaque);
    let (index, producer) = opaque
        .find(|(_, pass)| pass.entry() == entry)
        .ok_or(FrameError::MissingPass(entry))?;
    if targets(producer) != targets(alpha) {
        return Err(FrameError::AttachmentContract(entry));
    }
    Ok(Some(index))
}

pub(super) fn schedule(
    products: &[wgpu::Texture; 2],
    passes: &mut [PassDeclaration],
    views: &mut Vec<AttachmentView>,
    before_alpha: bool,
) -> Result<(), FrameError> {
    if let Some(index) = receiver_producer(passes, before_alpha)? {
        let opaque = &mut passes[index];
        // The residual, when declared, stays last so it lands at `@location(3)`.
        for (index, (resource, texture)) in resources().into_iter().zip(products).enumerate() {
            let product = if resource.name == "forward environment specular" {
                crate::frame::metadata::FrameProduct::forward_specular(texture.sample_count())
            } else {
                crate::frame::metadata::FrameProduct::reflection_factor(texture.sample_count())
            };
            let view = product.attachment(texture)?;
            opaque
                .additional_colors
                .insert(index, crate::compositor::attachment(resource, &view, false));
            views.push(view);
        }
    }
    Ok(())
}

fn application_source(shader: &str, terrain: bool, enabled: bool) -> String {
    application_metadata(source(shader, terrain), enabled)
}

pub(super) fn application_metadata(shader: String, enabled: bool) -> String {
    if !enabled {
        return shader;
    }
    shader
        .anchored(
            "ssr::forward::application_metadata",
            1,
            "// APPLICATION_FACTOR",
            "published_factor = rd_split_sum(f0, coefficients) * air;",
        )
        .anchored(
            "ssr::forward::application_metadata",
            1,
            "vec4<f32>(published_environment, 1.0)",
            "vec4<f32>(published_environment, published_visibility)",
        )
        .anchored(
            "ssr::forward::application_metadata",
            1,
            "vec4<f32>(published_factor, 1.0)",
            "vec4<f32>(published_factor, published_self_ao)",
        )
}

fn lighting_source(source: &str, terrain: bool) -> String {
    let source = source.anchored("ssr::forward::lighting_source", 1, "vec3<f32>(0.0); /* SCENE_ENVIRONMENT */",
        "forward_reflection(world_position, normal, f0, scene_environment_roughness(roughness_in), ao, ambient_occlusion);");
    if terrain {
        source
    } else {
        source.anchored("ssr::forward::lighting_source", 1,
            "forward_reflection(world_position, normal, f0, scene_environment_roughness(roughness_in), ao, ambient_occlusion)",
            "forward_reflection(world_position, scene_environment_normal(normal), f0, scene_environment_roughness(roughness_in), ao, ambient_occlusion)",
        ) + "\nfn scene_environment_normal(normal: vec3<f32>) -> vec3<f32> { if material.contact_surface.z > 0.0 { return reflection_normal(normal); } return normal; }"
    }
}

pub(crate) fn replay_source(source: &str, terrain: bool) -> String {
    let forward = include_str!("forward.wgsl");
    let declarations = forward.split("struct ReflectionOutput").next().unwrap();
    let function = forward
        .split("fn forward_reflection")
        .nth(1)
        .unwrap()
        .split("fn reflection_output")
        .next()
        .unwrap();
    format!(
        "{}\n{}\n{declarations}\nfn forward_reflection{function}",
        lighting_source(source, terrain),
        include_str!("normal.wgsl")
    )
}
