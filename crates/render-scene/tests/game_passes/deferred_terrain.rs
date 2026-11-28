//! The terrain surface lit by a game's own passes. The game declares the terrain surface, so the
//! stock terrain draws stop. Before Opaque it draws the chunks the frame's stock selection lends
//! into a G-buffer of its own and into the frame's depth, with the material the stock terrain
//! lights a point with (`terrain_point_material` of the engine's terrain material WGSL, over the
//! lent terrain surface and palette material).
//! After Opaque its lighting pass samples that G-buffer through the reads the frame resolved for
//! it and lights each pixel with the engine's lighting WGSL and the frame's own uniform, as the
//! stock terrain pass lights its fragments. In a frame with a depth prepass it also draws the
//! terrain's depth after the prepass, where the stock prepass would have drawn it.
use super::common;
use super::deferred_terrain_chunks::{self as chunks, ChunkPass, SetZero, refusal};
use super::deferred_terrain_lighting::{self as lighting, READS};
use super::deferred_terrain_prefix as prefix;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{
    AttachmentView, BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature,
    GamePlace, PassDeclaration, PassEntry, PassSlot, PrepareContext, PreparedFeature, ResourceRef,
};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, PreparedProgramDraw, ProgramRuntime,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, DepthAccess, FrameCamera, FrameCameraHandle, FrameSceneGroup,
        FrameSceneGroupHandle, FrameShadowHandle, FrameShadows, FrameTerrainHandle,
        FrameTerrainMaterial, GameBuffer, GameBufferDeclaration, GameBufferUsage, GameBuild,
        GameFeatureFactory, GamePassSpec, GameResources, GameTargets, PassTarget, SampledMatch,
        StockReplacement, TargetDeclaration, TargetExtent,
    },
    frame::FRAME_UNIFORM_BYTES,
    wgpu,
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

/// The G-buffer's fragment stage, appended to the chunk program source: the stock terrain's
/// material at each pixel (albedo, the normal-mapped normal, roughness and
/// metalness), the normal of the triangle the pixel lies on, and the scene position, packed into
/// the targets of [`TARGETS`].
const GBUFFER_WGSL: &str = "
struct Out {
    @location(0) albedo_roughness: vec4<f32>,
    @location(1) normal_metalness: vec4<f32>,
    @location(2) facet: vec4<f32>,
    @location(3) position: vec4<f32>,
}
@fragment fn fs(v: Varying) -> Out {
    let point = terrain_point_material(point_of(v));
    let surface = surface_of(v.position, point);
    return Out(
        vec4<f32>(surface.albedo, surface.properties.x),
        vec4<f32>(surface.normal, surface.properties.y),
        vec4<f32>(point.facet, 1.0),
        vec4<f32>(v.position, 1.0),
    );
}";

/// The surface a G-buffer stores at a point: the terrain material as it is.
const UNDECALED_WGSL: &str = "
struct Surface { albedo: vec3<f32>, properties: vec2<f32>, normal: vec3<f32> }
fn surface_of(position: vec3<f32>, point: TerrainPointMaterial) -> Surface {
    return Surface(point.albedo, vec2<f32>(point.roughness, point.metalness), point.normal);
}";

/// The surface a G-buffer stores at a point: the terrain material with the scene's decals
/// projected onto it as the stock terrain projects them, receiver class terrain.
const DECALED_WGSL: &str = "
fn surface_of(position: vec3<f32>, point: TerrainPointMaterial) -> SceneDecalSurface {
    return scene_project_decals(position, point.geometric, 2u, point.albedo,
        vec2<f32>(point.roughness, point.metalness), point.normal);
}";

/// What the game saw in the frames it prepared.
#[derive(Default)]
pub(super) struct Seen {
    pub(super) chunks: Vec<usize>,
    pub(super) lighting_builds: u32,
    pub(super) matches: Vec<SampledMatch>,
    /// How many cascades each shadowed lighting pass was lent.
    pub(super) cascades: Vec<usize>,
}

pub(super) type Shared = Arc<Mutex<Seen>>;

pub(super) struct DeferredTerrain {
    seen: Shared,
    /// Whether the lighting pass is shadowed by the stock cascades.
    shadowed: bool,
    /// Whether the G-buffer projects the scene's decals through the stock frame group.
    decals: bool,
}

impl DeferredTerrain {
    /// The game, reporting what it saw to `seen`.
    pub(super) fn new(seen: Shared) -> Self {
        Self {
            seen,
            shadowed: false,
            decals: false,
        }
    }

    /// The same game, projecting the scene's decals onto its G-buffer.
    pub(super) fn with_decals(self) -> Self {
        Self {
            decals: true,
            ..self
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

    fn reads_terrain_material(&self) -> bool {
        true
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

    /// The pass after the depth prepass that draws the terrain's depth, which the stock prepass
    /// does not draw while the game replaces the terrain surface.
    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(prefix::build(context)))
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 24),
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
                frame_group: self.decals.then(|| context.frame_group.clone()),
                resources: context.resources.clone(),
                buffers,
                seen: self.seen.clone(),
                shadowed: self.shadowed,
                state: Mutex::new(State {
                    runtime,
                    gbuffer: None,
                    lighting: None,
                    chunks: Vec::new(),
                    frame_group: None,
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
    /// The stock frame group, for a game that projects the scene's decals.
    frame_group: Option<FrameSceneGroupHandle>,
    resources: GameResources,
    buffers: Buffers,
    seen: Shared,
    shadowed: bool,
    state: Mutex<State>,
}

struct State {
    runtime: ProgramRuntime,
    /// Made at the first frame, over the material the frame lends.
    gbuffer: Option<GraphicsProgram>,
    /// Made at the first frame, with the overrides the frame's lighting is specialized with.
    lighting: Option<GraphicsProgram>,
    chunks: Vec<PreparedProgramDraw>,
    /// The stock frame group the G-buffer draws bind, lent in the frame being prepared.
    frame_group: Option<FrameSceneGroup>,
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
            .map(|handle| {
                handle
                    .current()
                    .map_err(|error| refusal(&format!("the frame shadows: {error}")))
            })
            .transpose()
    }

    /// Copies the frame's uniform into the game's buffer.
    fn write_frame_uniform(
        &self,
        context: &mut PrepareContext<'_>,
        camera: &FrameCamera,
    ) -> Result<(), FrameError> {
        self.parts
            .resources
            .write(context, self.parts.buffers.frame, 0, &camera.uniform)
            .map_err(|error| refusal(&error))
    }

    /// Copies the stock receivers' uniform into the game's buffer, for a shadowed game.
    fn write_shadow_uniform(&self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let Some(shadows) = self.shadows()? else {
            return Ok(());
        };
        assert_eq!(shadows.uniform.len(), SHADOW_UNIFORM_BYTES);
        let lent = shadows.cascades.len();
        self.parts.seen.lock().unwrap().cascades.push(lent);
        self.parts
            .resources
            .write(context, self.parts.buffers.shadow, 0, &shadows.uniform)
            .map_err(|error| refusal(&error))
    }

    /// The game's frame uniform, then the imports of `material`.
    fn material_imports(&self, material: &FrameTerrainMaterial) -> Result<Vec<Import>, FrameError> {
        let frame = self
            .parts
            .resources
            .import_buffer(
                EngineSemantic::named("scene.frame"),
                self.parts.buffers.frame,
            )
            .map_err(|error| refusal(&error))?;
        Ok(chunks::material_imports(material, Some(frame)))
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
        let target = PassTarget::of(context, GBUFFER)?;
        let Some(material) = chunks::material(&self.parts.terrain)? else {
            state.chunks.clear();
            return Ok(());
        };
        let group = self
            .parts
            .frame_group
            .as_ref()
            .map(FrameSceneGroupHandle::current)
            .transpose()?;
        let imports = match &group {
            Some(_) => chunks::material_imports(&material, None),
            None => self.material_imports(&material)?,
        };
        let State {
            runtime, gbuffer, ..
        } = &mut *state;
        let program =
            gbuffer.get_or_insert_with(|| gbuffer_program(runtime, &material, group.as_ref()));
        let mut pass = ChunkPass {
            runtime,
            program,
            target: &target,
            state: target.render_state(self.raster()?),
            imports: &imports,
        };
        let draws = pass.draws(context.device(), &chunks, camera.view_projection)?;
        state.chunks = draws;
        state.frame_group = group;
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
    /// Prepares the passes the frame being prepared records. A depth-fitted capture records the
    /// G-buffer in the depth prefix its cascades are fitted to, before there are cascades to
    /// lend, and the lighting pass in the fitted suffix.
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let camera = self.parts.camera.current()?;
        self.write_frame_uniform(context, &camera)?;
        let mut state = self.parts.state.lock().unwrap();
        if records(context, GBUFFER) {
            self.prepare_chunks(context, &camera, &mut state)?;
        }
        if records(context, LIGHTING) {
            self.write_shadow_uniform(context)?;
            self.prepare_light(context, &camera, &mut state)?;
        }
        Ok(())
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) {
        let state = self.parts.state.lock().unwrap();
        if context.entry == GBUFFER {
            if let Some(group) = &state.frame_group {
                pass.set_bind_group(0, &group.group(), &[]);
            }
            for draw in &state.chunks {
                draw.record(pass);
            }
        } else {
            state.light.as_ref().expect("prepared").record(pass);
        }
    }
}

/// The G-buffer program over `material`: it projects the scene's decals through the lent
/// stock frame group when there is one, and reads its own frame uniform otherwise.
fn gbuffer_program(
    runtime: &ProgramRuntime,
    material: &FrameTerrainMaterial,
    group: Option<&FrameSceneGroup>,
) -> GraphicsProgram {
    if let Some(group) = group {
        let wgsl = format!("{DECALED_WGSL}\n{GBUFFER_WGSL}");
        chunks::program(runtime, material, &wgsl, SetZero::Lent(group))
    } else {
        let wgsl = format!("{UNDECALED_WGSL}\n{GBUFFER_WGSL}");
        chunks::program(runtime, material, &wgsl, SetZero::Imported(Vec::new()))
    }
}

/// Whether the frame being prepared records `entry`: it plans it, and a geometry prefix the frame
/// already submitted did not record it.
fn records(context: &PrepareContext<'_>, entry: PassEntry) -> bool {
    context.pass(entry).is_ok() && !context.completed_in_prefix(entry)
}
