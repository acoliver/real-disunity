//! The terrain surface lit by a game's own passes. The game declares the terrain surface, so the
//! stock terrain draws stop. Before Opaque it draws the chunks the frame's stock selection lends
//! into a G-buffer of its own (albedo, normal, roughness and metalness) and into the frame's depth,
//! sampling the resident maps of the terrain's material as the stock terrain does for a single
//! neutral surface.
//! After Opaque its lighting pass samples that G-buffer and the depth through the reads the frame
//! resolved for it, rebuilds each pixel's scene position from the depth and lights it with the
//! engine's lighting WGSL and the frame's own uniform, as the stock terrain pass lights its
//! fragments. The frame is compared with the stock forward frame pixel by pixel, and the two are
//! written beside each other with their difference for a reader to see.
use super::common::{self, texture_binding, uniform_binding};
use super::fixture::{Rig, SIZE, streamed_terrain_scene, view};
use super::frame_diff::{difference, write_side_by_side};
use super::shadowed::effects_with;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::{RenderScene, SceneTerrainAppearance, TextureHandle};
use worldrunner_render_post::{
    AttachmentView, BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature,
    GamePlace, PassDeclaration, PassEntry, PassSlot, PrepareContext, PreparedFeature, ResourceRef,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedIndices, ImportedVertexInput,
    PreparedProgramDraw, ProgramRuntime,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, DepthAccess, FrameCamera, FrameCameraHandle, FrameSceneTexturesHandle,
        FrameTerrainHandle, GameBuffer, GameBufferDeclaration, GameBufferUsage, GameBuild,
        GameFeatureFactory, GamePassSpec, GamePasses, GameResources, GameSampler, GameTargets,
        PassTarget, SampledMatch, StockReplacement, TargetDeclaration, TargetExtent,
    },
    draw::TerrainChunkDraw,
    frame::FRAME_UNIFORM_BYTES,
    geometry::{VERTEX_STRIDE, vertex_attributes},
    shader::SCENE_LIGHTING_WGSL,
    wgpu::{self, util::DeviceExt},
};

const GBUFFER: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::BeforeOpaque), 0);
const LIGHTING: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0);
const ALBEDO: &str = "terrain.albedo";
const NORMAL: &str = "terrain.normal";
const SURFACE: &str = "terrain.surface";
/// The G-buffer targets in attachment order, with the binding of each in the lighting pass.
const TARGETS: [(&str, wgpu::TextureFormat, u32); 3] = [
    (ALBEDO, wgpu::TextureFormat::Rgba8Unorm, 1),
    (NORMAL, wgpu::TextureFormat::Rgba16Float, 2),
    (SURFACE, wgpu::TextureFormat::Rgba8Unorm, 3),
];

/// The G-buffer of a single neutral terrain surface: its albedo, its tangent-space normal map
/// applied in the east/north frame of the pixel's normal, and roughness and metalness from the
/// green and blue of its packed map, as the stock terrain reads them. The maps are sampled at the
/// scene position in metres; the fixture's maps are one texel, so the comparison does not test the
/// terrain's UV scale or rotation.
const GBUFFER_WGSL: &str = "
@group(0) @binding(0) var albedo_map: texture_2d<f32>;
@group(0) @binding(1) var normal_map: texture_2d<f32>;
@group(0) @binding(2) var rough_metal_map: texture_2d<f32>;
@group(0) @binding(3) var material_sampler: sampler;
struct In {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
}
struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) position: vec3<f32>,
}
@vertex fn vs(v: In) -> Varying {
    let clip = mat4x4<f32>(v.c0, v.c1, v.c2, v.c3) * vec4<f32>(v.position, 1.0);
    return Varying(clip, v.normal, v.position);
}
struct Out {
    @location(0) albedo: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) surface: vec4<f32>,
}
@fragment fn fs(v: Varying) -> Out {
    let uv = v.position.xy;
    let albedo = textureSampleLevel(albedo_map, material_sampler, uv, 0.0).rgb;
    let packed = textureSampleLevel(normal_map, material_sampler, uv, 0.0).rg * 2.0 - 1.0;
    let mapped = vec3<f32>(packed, sqrt(max(0.0, 1.0 - dot(packed, packed))));
    let rough_metal = textureSampleLevel(rough_metal_map, material_sampler, uv, 0.0);
    let geometric = normalize(v.normal);
    let tangent = normalize(vec3<f32>(geometric.z, 0.0, -geometric.x));
    let bitangent = cross(geometric, tangent);
    let normal = normalize(tangent * mapped.x + bitangent * mapped.y + geometric * mapped.z);
    return Out(
        vec4<f32>(albedo, 1.0),
        vec4<f32>(normal, 1.0),
        vec4<f32>(0.0, rough_metal.g, rough_metal.b, 1.0),
    );
}";

/// Appended to the engine's lighting WGSL, which declares `frame` at group 0, binding 0.
const DEFERRED_WGSL: &str = "
@group(0) @binding(1) var albedo_map: texture_2d<f32>;
@group(0) @binding(2) var normal_map: texture_2d<f32>;
@group(0) @binding(3) var surface_map: texture_2d<f32>;
@group(0) @binding(4) var depth_map: texture_depth_2d;
struct Reconstruct { scene_from_clip: mat4x4<f32> }
@group(0) @binding(5) var<uniform> reconstruct: Reconstruct;
@vertex fn vs_deferred(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs_deferred(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(p.xy);
    let albedo = textureLoad(albedo_map, texel, 0);
    if albedo.a == 0.0 {
        discard;
    }
    let normal = normalize(textureLoad(normal_map, texel, 0).xyz);
    let surface = textureLoad(surface_map, texel, 0);
    let depth = textureLoad(depth_map, texel, 0);
    let size = vec2<f32>(textureDimensions(depth_map));
    let ndc = vec2<f32>(p.x / size.x * 2.0 - 1.0, 1.0 - p.y / size.y * 2.0);
    let scene = reconstruct.scene_from_clip * vec4<f32>(ndc, depth, 1.0);
    let position = scene.xyz / scene.w;
    let lighting = scene_surface_lighting(
        position, normal, albedo.rgb, vec3<f32>(surface.g, surface.b, 1.0), DIELECTRIC_F0,
    );
    return vec4<f32>(apply_exposure(apply_height_fog(lighting.color, position)), 1.0);
}";

/// What the game saw in the frames it prepared.
#[derive(Default)]
struct Seen {
    chunks: Vec<usize>,
    lighting_builds: u32,
    matches: Vec<SampledMatch>,
}

type Shared = Arc<Mutex<Seen>>;

struct DeferredTerrain {
    seen: Shared,
    /// The albedo, normal and packed roughness/metalness maps of the terrain's one surface.
    maps: [TextureHandle; 3],
}

impl DeferredTerrain {
    /// The game for `scene`, whose terrain has one surface of the neutral appearance and a
    /// material with all three maps.
    fn for_scene(scene: &RenderScene, seen: Shared) -> Self {
        let surfaces = scene.terrain().unwrap().surfaces();
        assert_eq!(surfaces.len(), 1, "one surface");
        assert_eq!(surfaces[0].appearance(), SceneTerrainAppearance::NEUTRAL);
        let material = &scene.resources().materials()[surfaces[0].material().raw() as usize];
        Self {
            seen,
            maps: [
                material.albedo(),
                material.normal().unwrap(),
                material.roughness_metallic().unwrap(),
            ],
        }
    }
}

impl GameFeatureFactory for DeferredTerrain {
    fn name(&self) -> &'static str {
        "deferred terrain"
    }

    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement::TERRAIN_SURFACE
    }

    fn resource_budget(&self) -> AllocationBudget {
        AllocationBudget(1 << 16)
    }

    fn targets(&self) -> Vec<TargetDeclaration> {
        TARGETS
            .map(|(name, format, _)| TargetDeclaration::new(name, format, TargetExtent::Frame))
            .to_vec()
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 24),
        );
        let gbuffer = common::graphics(
            &runtime,
            GBUFFER_WGSL,
            "vs",
            "fs",
            StageDeclarations::default(),
            gbuffer_declarations(),
        );
        let buffers = Buffers {
            frame: uniform(&context.resources, "deferred frame", FRAME_UNIFORM_BYTES),
            reconstruct: uniform(&context.resources, "deferred reconstruct", 64),
            sampler: context.resources.declare_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                ..Default::default()
            }),
        };
        Ok(Box::new(Game {
            targets: context.targets.clone(),
            parts: Rc::new(Parts {
                camera: context.camera.clone(),
                terrain: context.terrain.clone(),
                textures: context.scene_textures.clone(),
                maps: self.maps,
                resources: context.resources.clone(),
                buffers,
                seen: self.seen.clone(),
                gbuffer,
                state: Mutex::new(State {
                    runtime,
                    lighting: None,
                    chunks: Vec::new(),
                    light: None,
                }),
            }),
        }))
    }
}

fn uniform(resources: &GameResources, label: &str, bytes: usize) -> GameBuffer {
    resources
        .declare_buffer(&GameBufferDeclaration {
            label,
            usage: GameBufferUsage::Uniform,
            contents: &vec![0; bytes],
        })
        .unwrap()
}

/// The game's uniforms: the frame's own uniform, copied each frame, and the transform that
/// rebuilds a scene position from the depth.
struct Buffers {
    frame: GameBuffer,
    reconstruct: GameBuffer,
    sampler: GameSampler,
}

struct Parts {
    camera: FrameCameraHandle,
    terrain: FrameTerrainHandle,
    textures: FrameSceneTexturesHandle,
    maps: [TextureHandle; 3],
    resources: GameResources,
    buffers: Buffers,
    seen: Shared,
    gbuffer: GraphicsProgram,
    state: Mutex<State>,
}

struct State {
    runtime: ProgramRuntime,
    /// Made at the first frame, with the overrides the frame's lighting is specialized with.
    lighting: Option<GraphicsProgram>,
    chunks: Vec<PreparedProgramDraw>,
    /// The lighting draw, kept while the lighting pass samples what it binds.
    light: Option<PreparedProgramDraw>,
}

struct Game {
    targets: GameTargets,
    parts: Rc<Parts>,
}

impl FrameFeature for Game {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let gbuffer = GamePassSpec::new(GamePlace::BeforeOpaque, 0)
            .writing(TARGETS.map(|(name, _, _)| ColorOutput::Target(ResourceRef::new(name))))
            .with_depth(DepthAccess::ReadWrite);
        let lighting = GamePassSpec::new(GamePlace::AfterOpaque, 0)
            .writing([ColorOutput::Frame])
            .reading(TARGETS.map(|(name, _, _)| ResourceRef::new(name)))
            .with_depth(DepthAccess::ReadOnlySampled);
        Ok(FeatureDeclaration {
            passes: vec![
                self.targets.plan_pass(&gbuffer, passes, views)?,
                self.targets.plan_pass(&lighting, passes, views)?,
            ],
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(GameFrame {
            targets: self.targets.clone(),
            parts: self.parts.clone(),
        }))
    }
}

struct GameFrame {
    targets: GameTargets,
    parts: Rc<Parts>,
}

/// The semantics of the G-buffer program's material maps, in binding order.
const MAPS: [&str; 3] = [
    "terrain.albedo_map",
    "terrain.normal_map",
    "terrain.rough_metal_map",
];

fn gbuffer_declarations() -> StageDeclarations {
    let mut resources: Vec<_> = (0..)
        .zip(MAPS)
        .map(|(binding, name)| {
            texture_binding(
                binding,
                name,
                wgpu::TextureSampleType::Float { filterable: true },
            )
        })
        .collect();
    resources.push(ResourceBinding {
        at: BindingAddress { set: 0, binding: 3 },
        source: BindingSource::Engine(EngineSemantic::named("terrain.material_sampler")),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Sampler(wgpu::SamplerBindingType::Filtering),
    });
    StageDeclarations {
        resources: ResourceLayout::new(resources),
        constants: Vec::new(),
    }
}

/// The lighting program's bindings and the semantic each is sourced from.
fn lighting_declarations() -> StageDeclarations {
    let mut resources = vec![uniform_binding(0, "scene.frame")];
    for (name, _, binding) in TARGETS {
        resources.push(texture_binding(
            binding,
            name,
            wgpu::TextureSampleType::Float { filterable: false },
        ));
    }
    resources.push(texture_binding(
        4,
        "deferred.depth",
        wgpu::TextureSampleType::Depth,
    ));
    resources.push(uniform_binding(5, "deferred.reconstruct"));
    StageDeclarations {
        resources: ResourceLayout::new(resources),
        constants: Vec::new(),
    }
}

/// The lighting program, specialized as the frame's stock surface pipelines are.
fn lighting_program(runtime: &ProgramRuntime, camera: &FrameCamera) -> GraphicsProgram {
    let source: Arc<str> = Arc::from(format!("{SCENE_LIGHTING_WGSL}\n{DEFERRED_WGSL}"));
    let stage = |entry: &str, kind, declarations| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(source.clone()),
                entry_point: entry.to_owned(),
                kind,
            },
            declarations,
        )
        .unwrap()
    };
    let fragment = stage("fs_deferred", StageKind::Fragment, lighting_declarations())
        .with_overrides(&camera.lighting_constants)
        .unwrap();
    runtime
        .graphics_program(
            &stage(
                "vs_deferred",
                StageKind::Vertex,
                StageDeclarations::default(),
            ),
            &fragment,
        )
        .unwrap()
}

fn bytes(matrix: glam::Mat4) -> Vec<u8> {
    matrix
        .to_cols_array()
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

impl GameFrame {
    fn raster(&self) -> Result<RasterState, FrameError> {
        Ok(RasterState {
            cull: None,
            front_face: self.parts.camera.current()?.front_face,
            alpha_to_coverage: false,
        })
    }

    /// Copies the frame's uniform and the reconstruction transform into the game's buffers.
    fn write_uniforms(
        &self,
        context: &mut PrepareContext<'_>,
        camera: &FrameCamera,
    ) -> Result<(), FrameError> {
        let resources = &self.parts.resources;
        let buffers = &self.parts.buffers;
        resources
            .write(context, buffers.frame, 0, &camera.uniform)
            .map_err(|error| refusal(&error))?;
        let scene_from_clip = camera.view_projection.inverse();
        resources
            .write(context, buffers.reconstruct, 0, &bytes(scene_from_clip))
            .map_err(|error| refusal(&error))
    }

    fn chunk_draw(
        &self,
        state: &mut State,
        (target, raster, imports): (&PassTarget, RasterState, &[Import]),
        (chunk, transform): (&TerrainChunkDraw, &wgpu::Buffer),
    ) -> Result<PreparedProgramDraw, FrameError> {
        let buffers = chunk.buffers();
        let attributes = vertex_attributes();
        let vertices = ImportedVertexInput {
            buffer: buffers.vertices.clone(),
            stride: VERTEX_STRIDE,
            step: wgpu::VertexStepMode::Vertex,
            attributes: vec![attributes[0], attributes[1]],
        };
        let instance = ImportedVertexInput {
            buffer: transform.clone(),
            stride: 64,
            step: wgpu::VertexStepMode::Instance,
            attributes: wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4]
                .to_vec(),
        };
        let draw = state
            .runtime
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.parts.gbuffer,
                    state: &target.render_state(raster),
                    vertex_inputs: &[vertices, instance],
                    bindings: &[],
                    imports,
                    sets: &[],
                    geometry: &ImportedGeometry::Indexed(ImportedIndices {
                        buffer: buffers.indices.clone(),
                        format: wgpu::IndexFormat::Uint32,
                        first: 0,
                        count: buffers.index_count,
                        base_vertex: 0,
                    }),
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    instances: 0..1,
                    owners: &[],
                },
                target.signature().unwrap(),
            )
            .map_err(|error| common::program_error("deferred terrain", &error))?;
        target.admit("deferred terrain", &draw)?;
        Ok(draw)
    }

    /// The terrain material's resident maps and the game's sampler.
    fn material_imports(&self) -> Result<Vec<Import>, FrameError> {
        let textures = self
            .parts
            .textures
            .current()
            .map_err(|error| refusal(&error))?;
        let mut imports = MAPS
            .iter()
            .zip(self.parts.maps)
            .map(|(name, handle)| textures.import(EngineSemantic::named(*name), handle))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| refusal(&error))?;
        imports.push(
            self.parts
                .resources
                .import_sampler(
                    EngineSemantic::named("terrain.material_sampler"),
                    self.parts.buffers.sampler,
                )
                .map_err(|error| refusal(&error))?,
        );
        Ok(imports)
    }

    /// Prepares a draw of every lent chunk into the G-buffer.
    fn prepare_chunks(
        &self,
        context: &PrepareContext<'_>,
        camera: &FrameCamera,
        state: &mut State,
    ) -> Result<(), FrameError> {
        let chunks = self
            .parts
            .terrain
            .current()
            .ok()
            .flatten()
            .unwrap_or_default();
        self.parts.seen.lock().unwrap().chunks.push(chunks.len());
        let transform = context
            .device()
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("deferred terrain transform"),
                contents: &bytes(camera.view_projection),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let target = PassTarget::of(context, GBUFFER)?;
        let raster = self.raster()?;
        let imports = self.material_imports()?;
        state.chunks = chunks
            .iter()
            .map(|chunk| self.chunk_draw(state, (&target, raster, &imports), (chunk, &transform)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(())
    }

    /// The lighting draw's bindings of the targets and the depth, each mapped to its read.
    fn binds(
        context: &PrepareContext<'_>,
    ) -> Result<Vec<(EngineSemantic, ResourceRef)>, FrameError> {
        let depth = context
            .pass(LIGHTING)?
            .depth
            .as_ref()
            .ok_or(FrameError::AttachmentContract(LIGHTING))?
            .resource;
        let mut binds: Vec<_> = TARGETS
            .iter()
            .map(|(name, _, _)| (EngineSemantic::named(*name), ResourceRef::new(name)))
            .collect();
        binds.push((EngineSemantic::named("deferred.depth"), depth));
        Ok(binds)
    }

    fn light_imports(&self, context: &PrepareContext<'_>) -> Result<Vec<Import>, FrameError> {
        let resources = &self.parts.resources;
        let mut imports = vec![
            resources
                .import_buffer(
                    EngineSemantic::named("scene.frame"),
                    self.parts.buffers.frame,
                )
                .map_err(|error| refusal(&error))?,
            resources
                .import_buffer(
                    EngineSemantic::named("deferred.reconstruct"),
                    self.parts.buffers.reconstruct,
                )
                .map_err(|error| refusal(&error))?,
        ];
        for (name, _, _) in TARGETS {
            let texture = self.targets.texture(name)?;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            imports.push(Import::texture(EngineSemantic::named(name), texture, view));
        }
        let depth = PassTarget::sampled_depth(context, LIGHTING)?;
        imports.push(Import::texture(
            EngineSemantic::named("deferred.depth"),
            depth.texture().clone(),
            depth.sampled_view(),
        ));
        Ok(imports)
    }

    fn light_draw(
        &self,
        context: &PrepareContext<'_>,
        camera: &FrameCamera,
        state: &mut State,
    ) -> Result<PreparedProgramDraw, FrameError> {
        let target = PassTarget::of(context, LIGHTING)?;
        let program = state
            .lighting
            .get_or_insert_with(|| lighting_program(&state.runtime, camera))
            .clone();
        let imports = self.light_imports(context)?;
        let draw = state
            .runtime
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &program,
                    state: &target.render_state(self.raster()?),
                    vertex_inputs: &[],
                    bindings: &[],
                    imports: &imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &ImportedGeometry::Vertices { first: 0, count: 3 },
                    instances: 0..1,
                    owners: &[],
                },
                target.signature().unwrap(),
            )
            .map_err(|error| common::program_error("deferred lighting", &error))?;
        target.admit("deferred lighting", &draw)?;
        self.parts.seen.lock().unwrap().lighting_builds += 1;
        Ok(draw)
    }

    /// Keeps the lighting draw while the lighting pass samples what it binds, and prepares it
    /// again otherwise.
    fn prepare_light(
        &self,
        context: &PrepareContext<'_>,
        camera: &FrameCamera,
        state: &mut State,
    ) -> Result<(), FrameError> {
        let target = PassTarget::of(context, LIGHTING)?;
        let binds = Self::binds(context)?;
        if let Some(kept) = &state.light {
            let found = target.sampled_match(("deferred lighting", kept), context, &binds)?;
            self.parts.seen.lock().unwrap().matches.push(found);
            if found == SampledMatch::Current {
                return Ok(());
            }
        }
        let draw = self.light_draw(context, camera, state)?;
        target.admit_reads(("deferred lighting", &draw), context, &binds)?;
        state.light = Some(draw);
        Ok(())
    }
}

impl PreparedFeature for GameFrame {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let camera = self.parts.camera.current()?;
        self.write_uniforms(context, &camera)?;
        let mut state = self.parts.state.lock().unwrap();
        self.prepare_chunks(context, &camera, &mut state)?;
        self.prepare_light(context, &camera, &mut state)
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) {
        let state = self.parts.state.lock().unwrap();
        if context.entry == GBUFFER {
            for draw in &state.chunks {
                draw.record(pass);
            }
        } else {
            state.light.as_ref().expect("prepared").record(pass);
        }
    }
}

fn refusal(error: &dyn std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "deferred terrain",
        reason: error.to_string(),
    }
}

fn lit(rig: &mut Rig) {
    rig.light(&view(SIZE), &effects_with(None));
}

/// Renders three frames, so the streamed selection refines past its root, and returns the last.
fn three_frames(rig: &mut Rig) -> Vec<[u8; 4]> {
    let mut image = Vec::new();
    for _ in 0..3 {
        image = rig.render().unwrap();
    }
    image
}

#[test]
fn the_game_lights_the_lent_terrain_from_its_own_g_buffer_as_the_stock_pass_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = streamed_terrain_scene();
    let mut stock = Rig::new(&scene, SIZE, |_| {});
    lit(&mut stock);
    let seen = Shared::default();
    let game_factory = Arc::new(DeferredTerrain::for_scene(&scene, seen.clone()));
    let mut game = Rig::new(&scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(game_factory);
    });
    lit(&mut game);
    let stock_image = three_frames(&mut stock);
    let game_image = three_frames(&mut game);
    assert_eq!(
        game.gpu.statistics().passes.terrain.calls,
        0,
        "no stock terrain draw"
    );
    {
        let seen = seen.lock().unwrap();
        assert!(
            seen.chunks.iter().all(|&chunks| chunks > 0),
            "{:?}",
            seen.chunks
        );
        assert_eq!(seen.lighting_builds, 1, "the lighting draw is kept");
        assert_eq!(seen.matches, vec![SampledMatch::Current; 2]);
    }
    let centre = Rig::pixel(&game_image, SIZE[0] as usize / 2, SIZE[1] as usize / 2);
    assert!(
        centre[..3].iter().any(|&code| code > 0) && centre[..3].iter().any(|&code| code < 255),
        "the terrain is lit, neither black nor clipped: {centre:?}"
    );
    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side("deferred_terrain", &stock_image, &game_image);
    println!(
        "deferred terrain: {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
        found.differing,
        stock_image.len(),
        found.max,
        path.display()
    );
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
}
