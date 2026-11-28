//! The terrain surface lit by a game's own passes. The game declares the terrain surface, so the
//! stock terrain draws stop. Before Opaque it draws the chunks the frame's stock selection lends
//! into a G-buffer of its own and into the frame's depth, with the material the stock terrain
//! lights a point with (`terrain_point_material` of the engine's terrain material WGSL, over the
//! lent terrain surface and palette material).
//! After Opaque its lighting pass samples that G-buffer through the reads the frame resolved for
//! it and lights each pixel with the engine's lighting WGSL and the frame's own uniform, as the
//! stock terrain pass lights its fragments. The frame is compared with the stock forward frame pixel by pixel, and the two are
//! written beside each other with their difference for a reader to see.
use super::common;
use super::deferred_terrain_lighting::{self as lighting, READS};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{
    AttachmentView, BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature,
    GamePlace, PassDeclaration, PassEntry, PassSlot, PrepareContext, PreparedFeature, ResourceRef,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::StageDeclarations;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedIndices, ImportedVertexInput,
    PreparedProgramDraw, ProgramRuntime,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, DepthAccess, FrameCamera, FrameCameraHandle, FrameShadowHandle, FrameShadows,
        FrameTerrainHandle, GameBuffer, GameBufferDeclaration, GameBufferUsage, GameBuild,
        GameFeatureFactory, GamePassSpec, GameResources, GameTargets, PassTarget, SampledMatch,
        StockReplacement, TargetDeclaration, TargetExtent,
    },
    draw::TerrainChunkDraw,
    frame::FRAME_UNIFORM_BYTES,
    geometry::{VERTEX_STRIDE, vertex_attributes},
    shader::{SCENE_LIGHTING_WGSL, TERRAIN_MATERIAL_WGSL, TERRAIN_SURFACE_WGSL},
    wgpu::{self, util::DeviceExt},
};

const GBUFFER: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::BeforeOpaque), 0);
const LIGHTING: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0);
/// The G-buffer targets in attachment order: albedo with roughness, the shading normal with
/// metalness, the normal of the triangle the pixel lies on, which the shadowed receivers solve
/// their displacements on, and the scene position. The lighting pass reads them in the same
/// order. Every value is stored at full precision, as the forward pass holds them when it lights
/// the fragment: with mapped, blended surfaces an 8-bit albedo and surface moved 50 pixels by one
/// code. Four `Rgba32Float` targets are the 64 bytes per sample a pass may write.
const TARGETS: [wgpu::TextureFormat; 4] = [wgpu::TextureFormat::Rgba32Float; 4];
/// The size of the stock receivers' shadow uniform, which the game copies each frame.
const SHADOW_UNIFORM_BYTES: usize = 352;

/// The G-buffer, appended to the engine's lighting, terrain surface and terrain material WGSL:
/// the stock terrain's material at each pixel (albedo, the normal-mapped normal, roughness and
/// metalness), the normal of the triangle the pixel lies on, and the scene position, packed into
/// the targets of [`TARGETS`].
const GBUFFER_WGSL: &str = "
struct In {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
    @location(10) plane: u32,
}
struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) position: vec3<f32>,
    @location(2) @interpolate(flat) plane: u32,
    @location(3) skirt: vec2<f32>,
}
@vertex fn vs(v: In, @builtin(vertex_index) index: u32) -> Varying {
    let clip = mat4x4<f32>(v.c0, v.c1, v.c2, v.c3) * vec4<f32>(v.position, 1.0);
    return Varying(clip, normalize(v.normal), v.position, v.plane, terrain_skirt_axis(v.plane, index));
}
struct Out {
    @location(0) albedo_roughness: vec4<f32>,
    @location(1) normal_metalness: vec4<f32>,
    @location(2) facet: vec4<f32>,
    @location(3) position: vec4<f32>,
}
@fragment fn fs(v: Varying) -> Out {
    let point = terrain_point_material(TerrainPoint(v.clip, v.position, v.normal, v.plane, v.skirt));
    return Out(
        vec4<f32>(point.albedo, point.roughness),
        vec4<f32>(point.normal, point.metalness),
        vec4<f32>(point.facet, 1.0),
        vec4<f32>(v.position, 1.0),
    );
}";

/// What the game saw in the frames it prepared.
#[derive(Default)]
pub(super) struct Seen {
    pub(super) chunks: Vec<usize>,
    pub(super) lighting_builds: u32,
    pub(super) matches: Vec<SampledMatch>,
}

pub(super) type Shared = Arc<Mutex<Seen>>;

pub(super) struct DeferredTerrain {
    seen: Shared,
    /// Whether the lighting pass is shadowed by the stock cascades.
    shadowed: bool,
}

impl DeferredTerrain {
    /// The game, reporting what it saw to `seen`.
    pub(super) fn new(seen: Shared) -> Self {
        Self {
            seen,
            shadowed: false,
        }
    }

    /// The same game, lighting with the stock cascades' shadows.
    pub(super) fn shadowed(self) -> Self {
        Self {
            shadowed: true,
            ..self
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
        READS
            .iter()
            .zip(TARGETS)
            .map(|((name, _), format)| TargetDeclaration::new(name, format, TargetExtent::Frame))
            .collect()
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 24),
        );
        let gbuffer = common::graphics(
            &runtime,
            &format!(
                "{SCENE_LIGHTING_WGSL}\n{TERRAIN_SURFACE_WGSL}\n{TERRAIN_MATERIAL_WGSL}\n{GBUFFER_WGSL}"
            ),
            "vs",
            "fs",
            StageDeclarations {
                resources: ResourceLayout::new(vec![planes_binding()]),
                constants: Vec::new(),
            },
            gbuffer_declarations(),
        );
        let buffers = Buffers {
            frame: uniform(&context.resources, "deferred frame", FRAME_UNIFORM_BYTES),
            shadow: uniform(&context.resources, "deferred shadow", SHADOW_UNIFORM_BYTES),
        };
        Ok(Box::new(Game {
            targets: context.targets.clone(),
            parts: Rc::new(Parts {
                camera: context.camera.clone(),
                terrain: context.terrain.clone(),
                shadows: self.shadowed.then(|| context.shadows.clone()),
                resources: context.resources.clone(),
                buffers,
                seen: self.seen.clone(),
                shadowed: self.shadowed,
                gbuffer,
                state: Mutex::new(State {
                    runtime,
                    lighting: None,
                    chunks: Vec::new(),
                    light: None,
                    cascades: None,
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

/// The game's uniforms, copied each frame: the frame's own uniform and the stock shadow
/// receivers' uniform.
struct Buffers {
    frame: GameBuffer,
    shadow: GameBuffer,
}

struct Parts {
    camera: FrameCameraHandle,
    terrain: FrameTerrainHandle,
    /// The stock cascades, for a shadowed game.
    shadows: Option<FrameShadowHandle>,
    resources: GameResources,
    buffers: Buffers,
    seen: Shared,
    shadowed: bool,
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
    /// The cascade texture the kept lighting draw binds, for a shadowed game.
    cascades: Option<wgpu::Texture>,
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
            .writing(READS.map(|(name, _)| ColorOutput::Target(ResourceRef::new(name))))
            .with_depth(DepthAccess::ReadWrite);
        let lighting = GamePassSpec::new(GamePlace::AfterOpaque, 0)
            .writing([ColorOutput::Frame])
            .reading(READS.map(|(name, _)| ResourceRef::new(name)));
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

/// The lent terrain plane data, which both stages of the G-buffer program read.
fn planes_binding() -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: 1,
            binding: 23,
        },
        source: BindingSource::Engine(EngineSemantic::named("terrain.planes")),
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        kind: ResourceKind::Storage {
            access: StorageAccess::ReadOnly,
            min_size: 16,
        },
    }
}

/// A fragment binding of the G-buffer program at `at`, sourced from `name`.
fn fragment(at: (u32, u32), name: &str, kind: ResourceKind) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: at.0,
            binding: at.1,
        },
        source: BindingSource::Engine(EngineSemantic::named(name)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind,
    }
}

/// The G-buffer program's fragment bindings: the frame uniform, and the lent terrain surface and
/// palette material where the engine's terrain WGSL declares them.
fn gbuffer_declarations() -> StageDeclarations {
    let array = |sample| ResourceKind::Texture {
        dimension: wgpu::TextureViewDimension::D2Array,
        sample,
        multisampled: false,
    };
    let filterable = wgpu::TextureSampleType::Float { filterable: true };
    let resources = vec![
        fragment(
            (0, 0),
            "scene.frame",
            ResourceKind::Uniform { min_size: 16 },
        ),
        fragment(
            (1, 0),
            "terrain.block",
            ResourceKind::Uniform { min_size: 16 },
        ),
        fragment(
            (1, 1),
            "terrain.type_grid",
            ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Uint,
                multisampled: false,
            },
        ),
        fragment((1, 2), "terrain.albedo", array(filterable)),
        fragment((1, 3), "terrain.normal_map", array(filterable)),
        fragment((1, 4), "terrain.rough_metal", array(filterable)),
        fragment(
            (1, 5),
            "terrain.sampler",
            ResourceKind::Sampler(wgpu::SamplerBindingType::Filtering),
        ),
        planes_binding(),
    ];
    StageDeclarations {
        resources: ResourceLayout::new(resources),
        constants: Vec::new(),
    }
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

    /// The stock cascades of the frame, for a shadowed game.
    fn shadows(&self) -> Result<Option<FrameShadows>, FrameError> {
        self.parts
            .shadows
            .as_ref()
            .map(|handle| handle.current().map_err(|error| refusal(&error)))
            .transpose()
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
        if let Some(shadows) = self.shadows()? {
            assert_eq!(shadows.uniform.len(), SHADOW_UNIFORM_BYTES);
            resources
                .write(context, buffers.shadow, 0, &shadows.uniform)
                .map_err(|error| refusal(&error))?;
        }
        Ok(())
    }

    fn chunk_draw(
        &self,
        state: &mut State,
        (target, raster, imports): (&PassTarget, RasterState, &[Import]),
        (chunk, transform, device): (&TerrainChunkDraw, glam::Mat4, &wgpu::Device),
    ) -> Result<PreparedProgramDraw, FrameError> {
        let buffers = chunk.buffers();
        let mut instance_bytes = bytes(transform);
        instance_bytes.extend(chunk.plane_index().to_le_bytes());
        instance_bytes.extend([0; 12]);
        let instance = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("deferred terrain instance"),
            contents: &instance_bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        let attributes = vertex_attributes();
        let vertices = ImportedVertexInput {
            buffer: buffers.vertices.clone(),
            stride: VERTEX_STRIDE,
            step: wgpu::VertexStepMode::Vertex,
            attributes: vec![attributes[0], attributes[1]],
        };
        let instance = ImportedVertexInput {
            buffer: instance,
            stride: 80,
            step: wgpu::VertexStepMode::Instance,
            attributes: wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 10 => Uint32]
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

    /// The frame uniform, and the lent terrain surface and palette material.
    fn material_imports(&self) -> Result<Vec<Import>, FrameError> {
        let surface = self
            .parts
            .terrain
            .surface()
            .map_err(|error| refusal(&error))?
            .expect("the scene has terrain");
        let material = surface
            .material
            .expect("the terrain blends a palette of surfaces");
        let array = |name: &str, (texture, view): (wgpu::Texture, wgpu::TextureView)| {
            Import::texture_array(EngineSemantic::named(name), texture, view)
        };
        let (grid, grid_view) = material.type_grid;
        Ok(vec![
            self.parts
                .resources
                .import_buffer(
                    EngineSemantic::named("scene.frame"),
                    self.parts.buffers.frame,
                )
                .map_err(|error| refusal(&error))?,
            Import::buffer(EngineSemantic::named("terrain.block"), surface.uniform),
            Import::buffer(EngineSemantic::named("terrain.planes"), surface.planes),
            Import::texture(EngineSemantic::named("terrain.type_grid"), grid, grid_view),
            array("terrain.albedo", material.albedo),
            array("terrain.normal_map", material.normal),
            array("terrain.rough_metal", material.rough_metal),
            Import::sampler(EngineSemantic::named("terrain.sampler"), material.sampler),
        ])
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
        let transform = camera.view_projection;
        let target = PassTarget::of(context, GBUFFER)?;
        let raster = self.raster()?;
        let imports = self.material_imports()?;
        state.chunks = chunks
            .iter()
            .map(|chunk| {
                self.chunk_draw(
                    state,
                    (&target, raster, &imports),
                    (chunk, transform, context.device()),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(())
    }

    /// The lighting draw's bindings of the targets, each mapped to its read.
    fn binds() -> Vec<(EngineSemantic, ResourceRef)> {
        READS
            .iter()
            .map(|(name, _)| (EngineSemantic::named(*name), ResourceRef::new(name)))
            .collect()
    }

    fn light_imports(&self) -> Result<Vec<Import>, FrameError> {
        let mut imports = vec![
            self.parts
                .resources
                .import_buffer(
                    EngineSemantic::named("scene.frame"),
                    self.parts.buffers.frame,
                )
                .map_err(|error| refusal(&error))?,
        ];
        for (name, _) in READS {
            let texture = self.targets.texture(name)?;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            imports.push(Import::texture(EngineSemantic::named(name), texture, view));
        }
        if let Some(shadows) = self.shadows()? {
            imports.extend(self.shadow_imports(&shadows)?);
        }
        Ok(imports)
    }

    /// The frame's shadow uniform as the game copied it, and the stock cascades and their
    /// comparison sampler.
    fn shadow_imports(&self, shadows: &FrameShadows) -> Result<[Import; 3], FrameError> {
        Ok([
            self.parts
                .resources
                .import_buffer(
                    EngineSemantic::named("deferred.shadow"),
                    self.parts.buffers.shadow,
                )
                .map_err(|error| refusal(&error))?,
            Import::texture_view(
                EngineSemantic::named("deferred.cascades"),
                shadows.depth.texture().clone(),
                shadows.depth.clone(),
                wgpu::TextureViewDimension::D2Array,
            ),
            Import::sampler(
                EngineSemantic::named("deferred.compare"),
                shadows.sampler.clone(),
            ),
        ])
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
            .get_or_insert_with(|| lighting::program(&state.runtime, camera, self.parts.shadowed))
            .clone();
        let imports = self.light_imports()?;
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
        let binds = Self::binds();
        let cascades = self
            .shadows()?
            .map(|shadows| shadows.depth.texture().clone());
        if let Some(kept) = &state.light {
            let found = target.sampled_match(("deferred lighting", kept), context, &binds)?;
            self.parts.seen.lock().unwrap().matches.push(found);
            if found == SampledMatch::Current && state.cascades == cascades {
                return Ok(());
            }
        }
        let draw = self.light_draw(context, camera, state)?;
        target.admit_reads(("deferred lighting", &draw), context, &binds)?;
        state.light = Some(draw);
        state.cascades = cascades;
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
