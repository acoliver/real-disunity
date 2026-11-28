//! The streamed terrain a game's passes draw: the chunks the frame's stock selection admitted.
use super::lent::{FrameInputError, Lent};
use crate::draw::{SceneGpu, TerrainChunkDraw, TerrainChunkViewError};
use std::rc::Rc;
use worldrunner_render_post::FrameError;
use worldrunner_render_program::binding::ResourceBinding;
use worldrunner_render_program::runtime::Import;

#[cfg(test)]
pub(crate) mod probe;

/// Why the frame in flight has no terrain chunks to lend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameTerrainError {
    #[error("terrain chunks are lent only inside a frame")]
    OutsideFrame,
    #[error("the route of the frame in flight prepared no terrain")]
    NotPrepared,
    #[error("the scene's terrain is not streamed, so it has no chunks to lend")]
    NotStreamed,
    #[error(transparent)]
    View(#[from] TerrainChunkViewError),
}

impl From<FrameInputError> for FrameTerrainError {
    fn from(error: FrameInputError) -> Self {
        match error {
            FrameInputError::OutsideFrame => Self::OutsideFrame,
            FrameInputError::NotPrepared => Self::NotPrepared,
        }
    }
}

impl From<FrameTerrainError> for FrameError {
    fn from(error: FrameTerrainError) -> Self {
        Self::FeaturePreparation {
            feature: "frame terrain",
            reason: error.to_string(),
        }
    }
}

/// Where a game reads the streamed terrain of the frame in flight.
///
/// Each stock route publishes it after preparing the frame's terrain and before any feature
/// prepares, with the frame's finalized camera and raster extent. It holds the chunks the stock
/// camera draw would submit, in its order, with their neighbours and resident buffers, whether
/// or not the stock passes draw the terrain. A route that cannot lend records why, and only a
/// feature that reads the terrain sees it; the frame itself goes on. A depth prefix that a
/// route submits ahead of the frame publishes it too, before the prefix's features prepare,
/// with the chunks the rest of the frame lends: a depth-prefix feature reads the lent terrain
/// only; shadow, occlusion and environment inputs are `NotPrepared` there; see
/// [`GameFeatureFactory::build_depth_prefix`](super::GameFeatureFactory::build_depth_prefix).
///
/// The lent buffers are the renderer's own. Record draws from them in the frame that lent them;
/// do not keep them for later frames, write them or destroy them.
#[derive(Clone, Debug, Default)]
pub struct FrameTerrainHandle(
    /// The frame's chunks, `None` without terrain, or why it cannot lend them.
    Lent<Result<Option<Rc<[TerrainChunkDraw]>>, FrameTerrainError>>,
    /// The scene terrain's surface, `None` without terrain.
    Lent<Option<FrameTerrainSurface>>,
);

/// The buffers the stock terrain reads its surface from, as
/// [`TERRAIN_SURFACE_WGSL`](crate::shader::TERRAIN_SURFACE_WGSL) declares them: the terrain
/// uniform at group 1, binding 0, and the plane data at group 1, binding 23. A game pass that
/// binds them shades the lent chunks with the stock terrain's normals. They are the renderer's
/// own: bind them in the frame that lent them and never write them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameTerrainSurface {
    pub uniform: wgpu::Buffer,
    pub planes: wgpu::Buffer,
    /// The material the stock terrain shades its surfaces with this frame. `None` for a terrain
    /// whose surfaces are baked into pages while the frame has no resident root page, when the
    /// stock terrain draws no surface either, and when no factory declares
    /// [`GameFeatureFactory::reads_terrain_material`](super::GameFeatureFactory::reads_terrain_material)
    /// for a surface the game replaces, whose pages the frame then does not stage.
    pub material: Option<FrameTerrainMaterial>,
}

/// The material the stock terrain shades a point of its surface with, whichever source its
/// surfaces come from: a palette of arrays blended through the surface type grid, layers
/// composed by the layered source, or baked material pages read through the frame's page table. A game pass appends `wgsl` to the engine's lighting and
/// terrain surface WGSL and calls `terrain_point_material`; it declares `bindings`, the
/// material's group 1, and imports `imports`, which fill them. The resources are the renderer's
/// own: bind them in the frame that lent them and never write them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameTerrainMaterial {
    /// The material WGSL of the terrain's surface source, with `terrain_point_material`.
    pub wgsl: String,
    /// The bindings of group 1 the material reads, with the semantics `imports` fill.
    pub bindings: Vec<ResourceBinding>,
    pub imports: Vec<Import>,
}

/// The surface of `gpu`'s terrain, with the material it shades with this frame.
fn lend_surface(gpu: &SceneGpu) -> Option<FrameTerrainSurface> {
    let (resources, _) = gpu.terrain_resources()?;
    let material = gpu
        .terrain_material_lend()
        .map(|(surface, imports)| FrameTerrainMaterial {
            wgsl: crate::terrain::program::source::material_source(surface),
            bindings: crate::terrain::program::material_bindings(surface),
            imports,
        });
    Some(FrameTerrainSurface {
        uniform: resources.uniform.clone(),
        planes: resources.planes.clone(),
        material,
    })
}

impl FrameTerrainHandle {
    /// The chunks of the frame now being prepared; `None` when the scene has no terrain.
    ///
    /// # Errors
    /// [`FrameTerrainError`] outside a frame, in a frame whose route prepared no terrain, for a
    /// terrain that is not streamed, or when the frame's selection cannot be read. A previous
    /// frame's chunks are never returned.
    pub fn current(&self) -> Result<Option<Rc<[TerrainChunkDraw]>>, FrameTerrainError> {
        self.0.current()?
    }

    /// The surface of the frame's terrain; `None` when the scene has no terrain.
    ///
    /// # Errors
    /// [`FrameTerrainError`] outside a frame and in a frame whose route prepared no terrain.
    pub fn surface(&self) -> Result<Option<FrameTerrainSurface>, FrameTerrainError> {
        Ok(self.1.current()?)
    }

    /// Records what `gpu` prepared for this frame's view. Outside a frame nothing is lent.
    ///
    /// A frame's terrain is selected for one raster extent. A second publication in the same
    /// frame with another `viewport` lends `View(ViewMismatch)`, and the routes fail their own
    /// terrain preparation before they publish.
    pub(crate) fn publish(
        &self,
        gpu: &SceneGpu,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) {
        self.1.publish_with(|| lend_surface(gpu));
        self.0.publish_with(|| {
            let lent = lend(gpu, frame, viewport);
            #[cfg(test)]
            probe::record_publication(&lent);
            lent
        });
    }
}

fn lend(
    gpu: &SceneGpu,
    frame: &crate::frame::FrameUniform,
    viewport: [u32; 2],
) -> Result<Option<Rc<[TerrainChunkDraw]>>, FrameTerrainError> {
    match gpu.prepared_terrain_chunks(frame, viewport)? {
        Some(chunks) => Ok(Some(Rc::from(chunks))),
        None if gpu.has_terrain() => Err(FrameTerrainError::NotStreamed),
        None => Ok(None),
    }
}

impl crate::compositor::FrameRenderer {
    /// Lends the frame's prepared terrain, and the scene's resident textures, to the game's
    /// features, when there are any. Call it after the route prepares the frame's terrain and
    /// its material pages, with the same frame and raster extent.
    pub(crate) fn publish_game_terrain(
        &self,
        gpu: &SceneGpu,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) {
        if self.game.features > 0 {
            self.game_terrain.publish(gpu, frame, viewport);
        }
        self.publish_game_scene(gpu);
    }
}
