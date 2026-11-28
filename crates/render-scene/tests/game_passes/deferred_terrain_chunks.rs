//! The deferred terrain game's draws of the lent chunks, shared by its G-buffer pass and its pass
//! after the depth prepass: the vertex stage, the bindings and imports of the lent terrain
//! surface and palette material, and one prepared draw per chunk.
use super::common;
use worldrunner_render_post::FrameError;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::StageDeclarations;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedIndices, ImportedVertexInput,
    PreparedProgramDraw, ProgramRuntime,
};
use worldrunner_render_program::state::RenderState;
use worldrunner_render_scene::{
    compositor::{FrameTerrainHandle, PassTarget},
    draw::TerrainChunkDraw,
    geometry::{VERTEX_STRIDE, vertex_attributes},
    shader::{SCENE_LIGHTING_WGSL, TERRAIN_MATERIAL_WGSL, TERRAIN_SURFACE_WGSL},
    wgpu::{self, util::DeviceExt},
};

/// The vertex stage of a chunk draw, appended to [`terrain_source`]: each lent chunk at its
/// plane index, with the skirt axis of its vertex, as the stock terrain's vertex stage sets them.
const VERTEX_WGSL: &str = "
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
fn point_of(v: Varying) -> TerrainPoint {
    return TerrainPoint(v.clip, v.position, v.normal, v.plane, v.skirt);
}";

/// A chunk program's source: the engine's lighting, terrain surface and terrain material WGSL,
/// the chunk vertex stage, then `fragment`, which reads a `Varying` and may call `point_of`.
pub(super) fn terrain_source(fragment: &str) -> String {
    format!(
        "{SCENE_LIGHTING_WGSL}\n{TERRAIN_SURFACE_WGSL}\n{TERRAIN_MATERIAL_WGSL}\n{VERTEX_WGSL}\n{fragment}"
    )
}

/// The lent terrain plane data, which both stages of a chunk program read.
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

/// A fragment binding at `at`, sourced from `name`.
pub(super) fn fragment(at: (u32, u32), name: &str, kind: ResourceKind) -> ResourceBinding {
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

/// A chunk program over `runtime` whose fragment stage is `fragment`, declaring `extra`
/// fragment bindings beside the frame uniform and the lent terrain surface and palette material.
pub(super) fn program(
    runtime: &ProgramRuntime,
    fragment: &str,
    extra: Vec<ResourceBinding>,
) -> GraphicsProgram {
    common::graphics(
        runtime,
        &terrain_source(fragment),
        "vs",
        "fs",
        StageDeclarations {
            resources: ResourceLayout::new(vec![planes_binding()]),
            constants: Vec::new(),
        },
        material_declarations(extra),
    )
}

/// The fragment bindings of a chunk program: the frame uniform, the lent terrain surface and
/// palette material where the engine's terrain WGSL declares them, and `extra`.
fn material_declarations(extra: Vec<ResourceBinding>) -> StageDeclarations {
    let array = |sample| ResourceKind::Texture {
        dimension: wgpu::TextureViewDimension::D2Array,
        sample,
        multisampled: false,
    };
    let filterable = wgpu::TextureSampleType::Float { filterable: true };
    let uniform = ResourceKind::Uniform { min_size: 16 };
    let mut resources = vec![
        fragment((0, 0), "scene.frame", uniform),
        fragment((1, 0), "terrain.block", uniform),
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
    resources.extend(extra);
    StageDeclarations {
        resources: ResourceLayout::new(resources),
        constants: Vec::new(),
    }
}

/// `frame`, the game's copy of the frame uniform, then the lent terrain surface and palette
/// material.
pub(super) fn material_imports(
    terrain: &FrameTerrainHandle,
    frame: Import,
) -> Result<Vec<Import>, FrameError> {
    let surface = terrain
        .surface()
        .map_err(|error| refusal(&format!("the terrain surface: {error}")))?
        .expect("the scene has terrain");
    let material = surface
        .material
        .expect("the terrain blends a palette of surfaces");
    let array = |name: &str, (texture, view): (wgpu::Texture, wgpu::TextureView)| {
        Import::texture_array(EngineSemantic::named(name), texture, view)
    };
    let (grid, grid_view) = material.type_grid;
    Ok(vec![
        frame,
        Import::buffer(EngineSemantic::named("terrain.block"), surface.uniform),
        Import::buffer(EngineSemantic::named("terrain.planes"), surface.planes),
        Import::texture(EngineSemantic::named("terrain.type_grid"), grid, grid_view),
        array("terrain.albedo", material.albedo),
        array("terrain.normal_map", material.normal),
        array("terrain.rough_metal", material.rough_metal),
        Import::sampler(EngineSemantic::named("terrain.sampler"), material.sampler),
    ])
}

pub(super) fn bytes(matrix: glam::Mat4) -> Vec<u8> {
    matrix
        .to_cols_array()
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

pub(super) fn refusal(error: &dyn std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "deferred terrain",
        reason: error.to_string(),
    }
}

/// One pass's draws of the lent chunks with `program`, into `target` in `state`.
pub(super) struct ChunkPass<'a> {
    pub(super) runtime: &'a mut ProgramRuntime,
    pub(super) program: &'a GraphicsProgram,
    pub(super) target: &'a PassTarget,
    pub(super) state: RenderState,
    pub(super) imports: &'a [Import],
}

impl ChunkPass<'_> {
    /// A prepared draw of each of `chunks` through `view_projection`.
    pub(super) fn draws(
        &mut self,
        device: &wgpu::Device,
        chunks: &[TerrainChunkDraw],
        view_projection: glam::Mat4,
    ) -> Result<Vec<PreparedProgramDraw>, FrameError> {
        let mut draws = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            draws.push(self.draw(device, chunk, view_projection)?);
        }
        Ok(draws)
    }

    fn draw(
        &mut self,
        device: &wgpu::Device,
        chunk: &TerrainChunkDraw,
        view_projection: glam::Mat4,
    ) -> Result<PreparedProgramDraw, FrameError> {
        let buffers = chunk.buffers();
        let mut instance_bytes = bytes(view_projection);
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
        let draw = self
            .runtime
            .prepare_imported_draw(
                &ImportedDraw {
                    program: self.program,
                    state: &self.state,
                    vertex_inputs: &[vertices, instance],
                    bindings: &[],
                    imports: self.imports,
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
                self.target
                    .signature()
                    .map_err(|error| common::program_error("deferred terrain", &error))?,
            )
            .map_err(|error| common::program_error("deferred terrain", &error))?;
        self.target.admit("deferred terrain", &draw)?;
        Ok(draw)
    }
}
