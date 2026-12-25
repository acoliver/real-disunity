//! Relief frames keep independent metadata, then restore sharing on a later ordinary frame.
use super::*;
use crate::compositor::PrefixScene;
use crate::draw::PreparedScene;
use crate::shadows::ShadowedTarget;
use crate::test_support::upload_scene;
#[path = "depth_reuse_scene_depth.rs"]
mod scene_depth;
use scene_depth::{assert_scene_depth_is_the_nearer_surface, depths, read_scene_depth};

fn scenes() -> [RenderScene; 3] {
    let ordinary = source();
    let relief = impostor::relief_scene();
    let relief = relief
        .with_objects_and_effects(
            relief.geometry().objects().to_vec(),
            ordinary.effects().cloned(),
        )
        .unwrap();
    [ordinary.clone(), relief, ordinary]
}

fn combined_relief_scene() -> RenderScene {
    use worldrunner_render_plan::{SceneGeometry, SceneParts, SceneResources};
    let relief = scenes()[1].clone();
    let (mesh, format) = declared_quad_mesh();
    let mut meshes = relief.geometry().meshes().to_vec();
    meshes.push(mesh);
    let mut objects = relief.geometry().objects().to_vec();
    objects.push(SceneObject::new(
        worldrunner_render_plan::SceneTransform::IDENTITY,
        MeshHandle::from_raw(1),
        MaterialHandle::from_raw(1),
    ));
    let geometry = SceneGeometry::new(meshes, objects)
        .unwrap()
        .with_declared_formats(vec![format])
        .unwrap();
    let mut materials = relief.resources().materials().to_vec();
    let impostor = materials[0];
    materials.push(
        worldrunner_render_plan::SceneMaterial::new(worldrunner_render_plan::SceneMaterialParts {
            albedo: impostor.albedo(),
            normal: impostor.normal(),
            roughness_metallic: impostor.roughness_metallic(),
            ambient_occlusion: impostor.ambient_occlusion(),
            self_illumination: impostor.self_illumination(),
            roughness_micro: impostor.roughness_micro(),
            metalness_micro: impostor.metalness_micro(),
            alpha_mode: worldrunner_render_plan::SceneAlphaMode::Opaque,
            double_sided: impostor.double_sided(),
        })
        .unwrap(),
    );
    let resources = SceneResources::new(relief.resources().textures().to_vec(), materials).unwrap();
    RenderScene::new(SceneParts {
        resources,
        geometry,
        terrain: None,
        effects: relief.effects().cloned(),
    })
    .unwrap()
}

fn declared_quad_mesh() -> (SceneMesh, worldrunner_render_plan::DeclaredVertexFormat) {
    use worldrunner_render_plan::{
        AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat,
        DeclaredVertices,
    };
    let positions = [
        [-0.3_f32, -0.3, 0.0],
        [0.3, -0.3, 0.0],
        [0.3, 0.3, 0.0],
        [-0.3, 0.3, 0.0],
    ];
    let bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let mesh = SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: Some([1.0, 1.0, 1.0, 1.0]),
        },
        vec![0, 1, 2, 0, 2, 3].into(),
        ([-300, -300, 0], [300, 300, 0]),
    )])
    .unwrap();
    let format = DeclaredVertexFormat {
        name: "position".into(),
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    };
    (mesh, format)
}

fn declared_programs() -> crate::object::GameMaterialPrograms {
    use crate::object::{GameMaterialProgram, GameMaterialPrograms, GameStageSources};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use worldrunner_render_program::binding::ResourceLayout;
    use worldrunner_render_program::module::{StageKind, StageModule, StageSource};
    let shader = "
struct Frame { view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> frame: Frame;
struct Record { colour: vec4<f32> }
@group(3) @binding(1) var<storage, read> instance_data: array<Record>;
struct VertexOutput { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> }
@vertex fn vs_game(@location(0) position: vec3<f32>, @location(9) object: vec4<u32>,
    @location(3) c0: vec4<f32>, @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>, @location(6) c3: vec4<f32>) -> VertexOutput {
    let world = c0.xyz * position.x + c1.xyz * position.y + c2.xyz * position.z + c3.xyz;
    var output: VertexOutput;
    output.position = frame.view_projection * vec4<f32>(world, 1.0);
    output.colour = instance_data[object.x].colour;
    return output;
}
@fragment fn fs_gbuffer(input: VertexOutput) -> @location(0) vec4<f32> { return input.colour; }
@fragment fn fs_caster_masked(input: VertexOutput) { if (input.position.x < 256.0) { discard; } }
";
    let stage = |entry: &str, kind| StageModule {
        source: StageSource::Wgsl(Arc::from(shader)),
        entry_point: entry.into(),
        kind,
    };
    let stages = GameStageSources::new(
        stage("vs_game", StageKind::Vertex),
        stage("fs_gbuffer", StageKind::Fragment),
        Some(stage("fs_caster_masked", StageKind::Fragment)),
    );
    let program = GameMaterialProgram {
        format_id: 0,
        stages,
        material_layout: ResourceLayout::default(),
        materials: BTreeMap::from([(
            1,
            worldrunner_render_program::runtime::ImportTable::default(),
        )]),
        instance_stride: 48,
        instance_data: Arc::from(
            [[0.0_f32; 4], [0.25, 0.5, 0.75, 1.0], [0.25, 0.5, 0.75, 1.0]]
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
        caster_displacement: 0.0,
        skinned: false,
        imports: BTreeMap::new(),
    };
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
}

fn depth_route() -> crate::draw::DeferredRoute {
    use worldrunner_render_program::binding::{
        BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind,
    };
    crate::draw::DeferredRoute::new(vec![("lit", wgpu::TextureFormat::Rgba8Unorm)]).with_lighting(
        worldrunner_render_program::module::StageSource::Wgsl(std::sync::Arc::from(
            "@group(1) @binding(0) var lit: texture_2d<f32>; @fragment fn fs_lit(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return vec4<f32>(textureLoad(lit, vec2<i32>(at.xy), 0).rgb * 4.0, 1.0); }",
        )),
        "fs_lit",
        worldrunner_render_program::binding::ResourceLayout::new(vec![ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("deferred.lit")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        }]),
    )
}

struct ReliefRun {
    products: Vec<Vec<u8>>,
    gbuffer: Option<Vec<u8>>,
    depth_mode: crate::renderer::depth::DepthMode,
    distinct_depth: bool,
    combined_depth_stencil: bool,
    scene_depth: Vec<u8>,
    gbuffer_depth: Option<Vec<u8>>,
}

fn draw_relief_with_route(
    context: &GpuContext,
    source: &RenderScene,
    route: bool,
    shadows: bool,
) -> ReliefRun {
    let device = context.device();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: true,
            taa_velocity: true,
            ..ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let mut renderer = crate::compositor::FrameRenderer::hdr(
        context,
        SIZE,
        COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let mut gpu = upload_scene(device, context.submission(), source, &pipelines).unwrap();
    gpu.set_game_material_programs(&declared_programs())
        .unwrap();
    stage_quad(context, &mut gpu, &pipelines);
    if route {
        gpu.set_deferred_route(Some(depth_route()));
    }
    let mut shadowed = shadows.then(|| shadowed_relief(context, source, route));
    let products = draw_frame(
        context,
        &mut renderer,
        (&mut gpu, &pipelines),
        shadowed.as_mut(),
        source,
        4,
        0.125,
    );
    let observed = match shadowed.as_mut() {
        Some(shadowed) => observe_relief(context, &mut renderer, shadowed.scene_mut()),
        None => observe_relief(context, &mut renderer, &mut gpu),
    };
    let distinct_depth = renderer
        .ssao
        .as_ref()
        .is_some_and(|screen| screen.depth != *renderer.targets().depth().texture());
    ReliefRun {
        products,
        gbuffer: observed.gbuffer,
        depth_mode: observed.depth_mode,
        distinct_depth,
        combined_depth_stencil: observed.combined_depth_stencil,
        scene_depth: read_scene_depth(context, renderer.targets().depth().texture()),
        gbuffer_depth: observed.gbuffer_depth,
    }
}

struct ReliefObservation {
    gbuffer: Option<Vec<u8>>,
    gbuffer_depth: Option<Vec<u8>>,
    depth_mode: crate::renderer::depth::DepthMode,
    combined_depth_stencil: bool,
}

fn observe_relief(
    context: &GpuContext,
    renderer: &mut crate::compositor::FrameRenderer,
    gpu: &mut SceneGpu,
) -> ReliefObservation {
    let gbuffer = gpu
        .gbuffer_texture(0)
        .map(|texture| capture::read(context, &texture));
    let gbuffer_depth = gpu
        .gbuffer_textures()
        .last()
        .map(|texture| read_scene_depth(context, texture));
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let mode = renderer.forward_depth(gpu, &depth);
    let combined = depth.texture().format().has_stencil_aspect();
    ReliefObservation {
        gbuffer,
        gbuffer_depth,
        depth_mode: mode,
        combined_depth_stencil: combined,
    }
}

#[test]
fn gpu_lit_relief_shared_depth_is_produced_and_composed() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = combined_relief_scene();
    assert_eq!(source.geometry().objects().len(), 2);
    let baseline = draw_relief_with_route(&context, &source, false, false);
    let lit = draw_relief_with_route(&context, &source, true, false);
    assert_eq!(lit.depth_mode, crate::renderer::depth::DepthMode::Shared);
    assert!(
        lit.distinct_depth,
        "the unpaired relief prepass must not produce scene depth"
    );
    assert!(
        lit.combined_depth_stencil,
        "scene depth must be a combined depth-stencil target"
    );
    let gbuffer = lit
        .gbuffer
        .expect("the lit route must allocate its G-buffer");
    assert!(
        gbuffer.chunks_exact(4).any(|pixel| pixel[3] != 0),
        "the relief scene must draw into the G-buffer"
    );
    assert_lit_pixels_are_composed(&baseline.products, &lit.products, &gbuffer);
}

fn shadowed_relief(
    context: &GpuContext,
    source: &RenderScene,
    route: bool,
) -> crate::shadows::ShadowedScene {
    let mut shadowed = crate::shadows::ShadowedScene::new(
        context,
        PreparedScene::new(source).unwrap(),
        shadow_settings(),
        ShadowedTarget {
            velocity: false,
            ..ShadowedTarget::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let (gpu, pipelines) = shadowed.scene_and_pipelines_mut();
    gpu.set_game_material_programs(&declared_programs())
        .unwrap();
    stage_quad(context, gpu, pipelines);
    if route {
        gpu.set_deferred_route(Some(depth_route()));
    }
    shadowed
}
#[test]
fn gpu_shadowed_lit_relief_reuses_depth_and_composes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = combined_relief_scene();
    let baseline = draw_relief_with_route(&context, &source, false, true);
    let lit = draw_relief_with_route(&context, &source, true, true);
    assert_eq!(lit.depth_mode, crate::renderer::depth::DepthMode::Reuse);
    assert!(
        !lit.distinct_depth,
        "the shadowed receiver must pair SSAO depth"
    );
    assert!(
        lit.combined_depth_stencil,
        "scene depth must be combined depth-stencil"
    );
    let gbuffer = lit
        .gbuffer
        .expect("the shadowed lit route must allocate its G-buffer");
    assert_lit_pixels_are_composed(&baseline.products, &lit.products, &gbuffer);
}

struct ShadowedSharedRun {
    output: Vec<u8>,
    gbuffer: Option<Vec<u8>>,
    depth_mode: crate::renderer::depth::DepthMode,
}

fn shadowed_shared_frame(context: &GpuContext, route: bool) -> ShadowedSharedRun {
    let device = context.device();
    let original = combined_relief_scene();
    let mut effects = effect_parts();
    effects.ssao = Some(crate::ssr::neutral_ao());
    let source = original
        .with_objects_and_effects(
            original.geometry().objects().to_vec(),
            Some(SceneEffects::new(effects).unwrap()),
        )
        .unwrap();
    let mut renderer = crate::compositor::FrameRenderer::hdr(
        context,
        SIZE,
        COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let mut shadowed = shadowed_relief(context, &source, route);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth_texture =
        crate::ssao::passes::texture(device, SIZE, TextureFormat::Depth32FloatStencil8);
    let depth =
        AttachmentView::new(ResourceRef::new("external scene depth"), &depth_texture).unwrap();
    assert_eq!(depth_texture.sample_count(), 1);
    assert_eq!(depth_texture.format(), TextureFormat::Depth32FloatStencil8);
    let view = SceneView::new(
        pose(),
        camera(),
        Viewport {
            width: SIZE[0],
            height: SIZE[1],
        },
    )
    .unwrap();
    encode_shadowed_shared_frame(context, &mut renderer, &mut shadowed, &color, &depth, &view)
}

fn encode_shadowed_shared_frame(
    context: &GpuContext,
    renderer: &mut crate::compositor::FrameRenderer,
    shadowed: &mut crate::shadows::ShadowedScene,
    color: &AttachmentView,
    depth: &AttachmentView,
    view: &SceneView,
) -> ShadowedSharedRun {
    let device = context.device();
    let mut encoder = context.submission().begin(device).unwrap();
    shadowed
        .encode_with(
            context,
            view,
            crate::compositor::ColorDepth { color, depth },
            &mut encoder,
            renderer,
        )
        .unwrap();
    let depth_mode = renderer.forward_depth(shadowed.scene_mut(), depth);
    assert_eq!(depth_mode, crate::renderer::depth::DepthMode::Shared);
    let output = worldrunner_render_post::color_texture(
        device,
        "shadowed shared output",
        SIZE,
        COLOR_FORMAT,
    );
    renderer
        .encode_output(
            &mut encoder,
            &output.create_view(&TextureViewDescriptor::default()),
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let gbuffer = shadowed
        .scene_mut()
        .gbuffer_texture(0)
        .map(|texture| capture::read(context, &texture));
    ShadowedSharedRun {
        output: capture::read(context, &output),
        gbuffer,
        depth_mode,
    }
}

#[test]
fn gpu_shadowed_lit_relief_uses_external_shared_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let baseline = shadowed_shared_frame(&context, false);
    let lit = shadowed_shared_frame(&context, true);
    assert_eq!(lit.depth_mode, crate::renderer::depth::DepthMode::Shared);
    let gbuffer = lit
        .gbuffer
        .expect("the shadowed lit route must allocate its G-buffer");
    assert!(
        gbuffer.chunks_exact(4).any(|pixel| pixel[3] != 0),
        "shadowed shared route must draw G-buffer pixels"
    );
    assert_lit_pixels_are_composed(&[baseline.output], &[lit.output], &gbuffer);
}

#[test]
fn gpu_lit_shared_depth_clears_combined_depth_stencil_outside_reuse() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = combined_relief_scene();
    let baseline = draw_relief_with_route(&context, &source, false, false);
    let lit = draw_relief_with_route(&context, &source, true, false);
    assert_eq!(lit.depth_mode, crate::renderer::depth::DepthMode::Shared);
    assert!(
        lit.combined_depth_stencil,
        "the route must exercise combined depth-stencil attachments"
    );
    let gbuffer = lit
        .gbuffer
        .as_ref()
        .expect("the route must allocate its G-buffer");
    assert_lit_pixels_are_composed(&baseline.products, &lit.products, gbuffer);
    let gbuffer_depth = lit
        .gbuffer_depth
        .as_ref()
        .expect("the route must allocate its G-buffer depth");
    assert_scene_depth_is_the_nearer_surface(
        &depths(&baseline.scene_depth),
        &depths(gbuffer_depth),
        &depths(&lit.scene_depth),
    );
}

fn assert_lit_pixels_are_composed(baseline: &[Vec<u8>], lit: &[Vec<u8>], gbuffer: &[u8]) {
    let baseline = baseline.last().expect("the baseline frame has an output");
    let output = lit.last().expect("the lit frame has an output");
    assert_eq!(baseline.len(), output.len());
    assert_eq!(gbuffer.len(), output.len(), "G-buffer and frame extents");
    let mut lit_pixels = 0;
    let mut composed_pixels = 0;
    for (index, (before, after)) in baseline
        .chunks_exact(4)
        .zip(output.chunks_exact(4))
        .enumerate()
    {
        if gbuffer[index * 4 + 3] != 0 {
            lit_pixels += 1;
            assert_ne!(before, after, "G-buffer pixel {index} must be lit");
        } else {
            composed_pixels += 1;
            assert_eq!(before, after, "forward/background pixel {index}");
        }
    }
    assert!(
        lit_pixels > 0,
        "the route must light visible G-buffer pixels"
    );
    assert!(composed_pixels > 0, "the relief frame has composed pixels");
}

fn sequence(context: &GpuContext, independent: bool, shadows: bool) -> Vec<Vec<Vec<u8>>> {
    let sources = scenes();
    let device = context.device();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: true,
            taa_velocity: true,
            ..ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let mut renderer = FrameRenderer::hdr(
        context,
        SIZE,
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        sources[0].effects(),
    )
    .unwrap();
    if independent {
        renderer.independent_depth_for_test(device);
    }
    let depth = renderer.targets().depth().texture().clone();
    sources
        .iter()
        .zip([0.0, 0.125, 0.25])
        .enumerate()
        .map(|(index, (source, time))| {
            let mut gpu = upload_scene(device, context.submission(), source, &pipelines).unwrap();
            stage_quad(context, &mut gpu, &pipelines);
            assert_eq!(gpu.has_relief(), index == 1);
            let mut shadowed = shadows.then(|| {
                crate::shadows::ShadowedScene::new(
                    context,
                    PreparedScene::new(source).unwrap(),
                    shadow_settings(),
                    ShadowedTarget {
                        velocity: true,
                        ..ShadowedTarget::new(TextureFormat::Rgba16Float, 1)
                    },
                )
                .unwrap()
            });
            // Skip the helper's resize frames so reallocation cannot hide a missing restore.
            let products = draw_frame(
                context,
                &mut renderer,
                (&mut gpu, &pipelines),
                shadowed.as_mut(),
                source,
                index + 4,
                time,
            );
            assert_eq!(renderer.targets().depth().texture(), &depth);
            assert_eq!(
                renderer.ssao.as_ref().unwrap().depth == *renderer.targets().depth().texture(),
                !independent && (shadows || index != 1),
                "relief sharing requires a paired receiver payload; ordinary frames restore sharing"
            );
            products
        })
        .collect()
}

#[test]
fn gpu_relief_frame_preserves_products_and_restores_depth_reuse() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for shadows in [false, true] {
        assert_eq!(
            sequence(&context, true, shadows),
            sequence(&context, false, shadows),
            "shadows={shadows}"
        );
    }
}

#[test]
fn gpu_relief_ordinary_relief_retains_depth_without_draining_or_rebudgeting() {
    use crate::compositor::{ConfiguredFrameRenderer, RendererConfiguration};
    use worldrunner_render_gpu::configuration::AllocationBudget;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let [ordinary, relief, _] = scenes();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: true,
            taa_velocity: true,
            ..ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let mut settings = RendererConfiguration::new(SIZE, COLOR_FORMAT, ToneMap::Reinhard);
    settings.frame.format = TextureFormat::Rgba16Float;
    let effects = ordinary.effects().unwrap();
    settings.ssao = effects.ssao().copied();
    settings.ssr = effects.ssr().copied();
    settings.water = effects.water_bodies().to_vec();
    settings.post = crate::post::settings(effects).unwrap();
    let mut configured =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(64 * 1024 * 1024))
            .unwrap();
    let before = (
        configured.generation(),
        configured.budget(),
        configured.resident_bytes(&device.limits()).unwrap(),
    );
    let depth = configured
        .renderer_mut()
        .ssao
        .as_ref()
        .unwrap()
        .independent_depth
        .clone();
    let mut scenes = [&relief, &ordinary, &relief].map(|source| {
        (
            source,
            upload_scene(device, context.submission(), source, &pipelines).unwrap(),
        )
    });
    for (slot, (source, gpu)) in scenes.iter_mut().enumerate() {
        let renderer = configured.renderer_mut();
        renderer.select_frame_slot(slot);
        let color = AttachmentView::new(
            ResourceRef::new("scene color"),
            renderer.targets().scene().texture(),
        )
        .unwrap();
        let scene_depth = AttachmentView::new(
            ResourceRef::new("scene depth"),
            renderer.targets().depth().texture(),
        )
        .unwrap();
        let view = SceneView::new(
            pose(),
            camera(),
            Viewport {
                width: SIZE[0],
                height: SIZE[1],
            },
        )
        .unwrap();
        let frame = FrameUniform::new(&view, source.effects()).unwrap();
        let mut encoder = context.submission().begin(device).unwrap();
        renderer
            .encoding()
            .encode_scene(
                device,
                &mut encoder,
                PrefixScene {
                    gpu,
                    pipelines: &pipelines,
                },
                crate::compositor::ColorDepth {
                    color: &color,
                    depth: &scene_depth,
                },
                frame,
            )
            .unwrap();
        encoder.finish().submit().unwrap().index().unwrap();
        let screen = renderer.ssao.as_ref().unwrap();
        assert_eq!(screen.independent_depth, depth);
        assert_eq!(screen.depth == depth, slot != 1);
        assert_eq!(
            (
                configured.generation(),
                configured.budget(),
                configured.resident_bytes(&device.limits()).unwrap()
            ),
            before
        );
    }
}
