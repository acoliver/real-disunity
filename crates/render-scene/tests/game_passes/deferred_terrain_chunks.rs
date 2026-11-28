//! The deferred terrain game's draws of the lent chunks, shared by its G-buffer pass and its pass
//! after the depth prepass: the vertex stage, the program over the material the frame lends, and
//! one prepared draw per chunk.
use super::common;
use std::sync::Arc;
use worldrunner_render_post::FrameError;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedIndices, ImportedVertexInput,
    PreparedProgramDraw, ProgramRuntime,
};
use worldrunner_render_program::state::RenderState;
use worldrunner_render_scene::{
    compositor::{FrameSceneGroup, FrameTerrainHandle, FrameTerrainMaterial, PassTarget},
    draw::TerrainChunkDraw,
    geometry::{VERTEX_STRIDE, vertex_attributes},
    shader::{SCENE_DECALS_WGSL, SCENE_LIGHTING_WGSL, TERRAIN_SURFACE_WGSL},
    wgpu::{self, util::DeviceExt},
};

/// The vertex stage of a chunk draw, appended to the material WGSL: each lent chunk at its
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

/// A chunk program's source: the engine's lighting and terrain surface WGSL, the material WGSL
/// the frame lends, the chunk vertex stage, then `fragment`, which reads a `Varying` and may call
/// `point_of`.
fn terrain_source(material: &FrameTerrainMaterial, fragment: &str) -> String {
    format!(
        "{SCENE_LIGHTING_WGSL}\n{TERRAIN_SURFACE_WGSL}\n{}\n{VERTEX_WGSL}\n{fragment}",
        material.wgsl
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

/// Where a chunk program reads set 0 from.
pub(super) enum SetZero<'a> {
    /// The game's own copy of the frame uniform at binding 0, and these further bindings.
    Imported(Vec<ResourceBinding>),
    /// The stock frame group, with the frame uniform and the scene's decals, which the program
    /// lends and the pass binds; the source gains the decal projection.
    Lent(&'a FrameSceneGroup),
}

/// A chunk program over `runtime` whose fragment stage is `fragment`, shading with `material`
/// and reading set 0 from `set_zero`.
pub(super) fn program(
    runtime: &ProgramRuntime,
    material: &FrameTerrainMaterial,
    fragment_wgsl: &str,
    set_zero: SetZero<'_>,
) -> GraphicsProgram {
    let mut resources = Vec::new();
    let (source, external) = match set_zero {
        SetZero::Imported(extra) => {
            resources.push(fragment(
                (0, 0),
                "scene.frame",
                ResourceKind::Uniform { min_size: 16 },
            ));
            resources.extend(extra);
            (terrain_source(material, fragment_wgsl), Vec::new())
        }
        SetZero::Lent(group) => (
            terrain_source(material, &format!("{SCENE_DECALS_WGSL}\n{fragment_wgsl}")),
            vec![group.set().clone()],
        ),
    };
    resources.extend(material.bindings.iter().cloned());
    let stage = |entry: &str, kind, resources| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(Arc::from(source.as_str())),
                entry_point: entry.to_owned(),
                kind,
            },
            StageDeclarations {
                resources: ResourceLayout::new(resources),
                constants: Vec::new(),
            },
        )
        .unwrap()
    };
    runtime
        .graphics_program_in(
            &stage("vs", StageKind::Vertex, vec![planes_binding()]),
            &stage("fs", StageKind::Fragment, resources),
            &external,
        )
        .unwrap()
}

/// The material the frame's terrain shades with; `None` for a paged terrain whose root page is
/// not resident yet, which the stock terrain does not draw either.
pub(super) fn material(
    terrain: &FrameTerrainHandle,
) -> Result<Option<FrameTerrainMaterial>, FrameError> {
    Ok(terrain
        .surface()
        .map_err(|error| refusal(&format!("the terrain surface: {error}")))?
        .expect("the scene has terrain")
        .material)
}

/// `frame`, the game's copy of the frame uniform when it imports one, then the imports of
/// `material`.
pub(super) fn material_imports(
    material: &FrameTerrainMaterial,
    frame: Option<Import>,
) -> Vec<Import> {
    frame
        .into_iter()
        .chain(material.imports.iter().cloned())
        .collect()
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
