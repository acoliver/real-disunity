//! The UI frame: the runs of UI draws that a game's shader draws, as offscreen work.
//!
//! A run (see `UiLayers`) is drawn into its rectangle of the layer atlas by the game's own
//! program, at its camera renderer-list draw or at the non-camera tail. The viewer shows that rectangle at the sort
//! position of the run's first draw. The work is the world's own offscreen language, so the
//! adapter maps it with the code that maps every other frame: the shader, the material's values
//! and the built-in values such as the time are the ones a world frame has.
//!
//! The atlas is a render texture of the frame with an identity no world render texture has. Each
//! run is one mesh of the frame's host assets with a sub-mesh for each span of consecutive draws
//! that share a material and a texture. The mesh has the position, colour and the two texture
//! coordinate channels of an engine mesh, the first set and the second with four floats each, so
//! a UI shader reads every component the game set as it reads a canvas's. A draw is a quad of
//! four vertices, or a triangle of three.

use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use worldrunner_disunity_runtime::{MeshChannels, MeshRange};
use worldrunner_world_simulation::graphics::{
    MaterialId, OffscreenWork, RenderTextureId, ShaderProperties, TargetRef, TextureRef,
    TextureSlot, WorldRenderTexture, WorldSampler, dimension,
};
use worldrunner_world_simulation::ui::{
    UiExtraUv, UiTexture,
    presentation::{CanvasCamera, UiDraw, UiLayers, UiPresentation, UiRun},
};

use super::assets::{AssetError, Assets};
use super::builtins::{DEPTHLESS_PROJECTION_PARAMS, PROJECTION_PARAMS};
use super::ui_mesh::{UiVertices, canvas_colour_to_linear};
use crate::player_textures::FIRST_PLAYER_TEXTURE;
use worldrunner_disunity_runtime::{PlayerTexture, TextureSampler};

/// The slot a world never gives a render texture, with the generation 1 of a first one.
const ATLAS_BITS: u64 = (1 << 32) | 0xFFFF_FFFF;
const SCRATCH_BITS: u64 = (1 << 32) | 0xFFFF_FFFE;
/// The identity of the first run's mesh. Engine meshes are named from `1 << 41` up.
const FIRST_MESH: u64 = 1 << 62;
/// The `GraphicsFormat` of 8-bit RGBA in sRGB, the format of every screen.
const ATLAS_FORMAT: u32 = 4;
/// The property a UI shader samples its draw's image through.
pub(super) const MAIN_TEXTURE: &str = "_MainTex";
const CLIP_RECT: &str = "_ClipRect";

/// The render texture the runs are drawn into.
#[must_use]
pub fn atlas_id() -> RenderTextureId {
    RenderTextureId::from_bits(ATLAS_BITS)
}

/// The work of one frame's runs, and the meshes it draws.
#[derive(Clone, Debug)]
pub struct UiFrame {
    pub(super) runs: Vec<AtlasRun>,
    atlas: WorldRenderTexture,
    scratch: WorldRenderTexture,
    scratch_setup: [OffscreenWork; 3],
    meshes: BTreeMap<u64, MeshChannels>,
}

#[derive(Clone, Debug)]
pub(super) struct AtlasRun {
    pub(super) owner: Option<CanvasCamera>,
    pub(super) material: MaterialId,
    bounds: [u32; 4],
    /// World units per pixel of the canvas plane the run's vertices are mapped from; 1 for a
    /// run with no canvas camera.
    world_per_pixel: f32,
    projection: OffscreenWork,
    draws: Vec<OffscreenWork>,
    copy_in: OffscreenWork,
    copy_out: OffscreenWork,
}

impl UiFrame {
    /// The work that draws the runs of `layers`, or `None` for a presentation with none.
    #[must_use]
    pub fn new(plan: &UiPresentation, layers: &UiLayers, screen: [u32; 2]) -> Option<Self> {
        if layers.runs.is_empty() {
            return None;
        }
        let [width, height] = layers.atlas_size;
        let mut runs = Vec::new();
        let mut meshes = BTreeMap::new();
        for (number, run) in (0_u64..).zip(&layers.runs) {
            let identity = FIRST_MESH + number;
            meshes.insert(identity, mesh_of(plan, run));
            let (copy_in, copy_out) = scratch_copies(run);
            let owner = plan.draws[run.draws.start].canvas_camera;
            let world_per_pixel = owner.map_or(1., |owner| owner.world_per_pixel);
            runs.push(AtlasRun {
                owner,
                material: run.spans[0].material.id,
                bounds: run.bounds,
                world_per_pixel,
                projection: screen_projection(screen, world_per_pixel),
                draws: run_draws(run, identity, world_per_pixel),
                copy_in,
                copy_out,
            });
        }
        Some(Self {
            runs,
            atlas: WorldRenderTexture {
                width,
                height,
                format: ATLAS_FORMAT,
                depth_bits: 0,
                depth_stencil_format: 0,
                mip_count: 1,
                auto_generate_mips: false,
                srgb: true,
                dimension: dimension::TEX_2D,
                volume_depth: 1,
                sampler: WorldSampler::default(),
                generation: 0,
            },
            scratch: WorldRenderTexture {
                width: screen[0],
                height: screen[1],
                format: ATLAS_FORMAT,
                depth_bits: 24,
                depth_stencil_format: 0,
                mip_count: 1,
                auto_generate_mips: false,
                srgb: true,
                dimension: dimension::TEX_2D,
                volume_depth: 1,
                sampler: WorldSampler::default(),
                generation: 0,
            },
            scratch_setup: scratch_setup(screen),
            meshes,
        })
    }

    /// The size of the atlas the work draws into, in pixels.
    #[must_use]
    pub fn atlas_size(&self) -> [u32; 2] {
        [self.atlas.width, self.atlas.height]
    }

    pub(crate) fn render_texture(&self, id: RenderTextureId) -> Option<&WorldRenderTexture> {
        match id.to_bits() {
            ATLAS_BITS => Some(&self.atlas),
            SCRATCH_BITS => Some(&self.scratch),
            _ => None,
        }
    }

    pub(crate) fn render_texture_ids() -> [RenderTextureId; 2] {
        [atlas_id(), scratch_id()]
    }

    #[cfg(test)]
    pub(super) fn render_textures_mut(&mut self) -> [&mut WorldRenderTexture; 2] {
        [&mut self.atlas, &mut self.scratch]
    }

    pub(super) fn work(&self) -> impl Iterator<Item = &OffscreenWork> {
        self.runs.iter().flat_map(|run| &run.draws)
    }

    /// Share scratch passes only among runs already assigned the same draw position and globals.
    pub(super) fn scratch_work<'a>(
        &'a self,
        runs: &'a [&AtlasRun],
    ) -> impl Iterator<Item = (&'a OffscreenWork, Option<CanvasCamera>)> {
        run_batches(runs).into_iter().flat_map(move |batch| {
            let runs = &runs[batch];
            let draws = run_inputs(runs);
            // Seed the blend destinations from the atlas, including any earlier batch's writes.
            runs.iter()
                .map(|run| &run.copy_in)
                .chain(&self.scratch_setup)
                .map(|work| (work, None))
                .chain(draws)
                .chain(std::iter::once((&OffscreenWork::DisableScissor, None)))
                .chain(runs.iter().map(|run| (&run.copy_out, None)))
        })
    }

    pub(super) fn meshes(&self) -> impl Iterator<Item = u64> + '_ {
        self.meshes.keys().copied()
    }

    /// The assets of the frame: the run meshes, and `host`'s for everything else.
    #[must_use]
    pub fn assets<'a>(&'a self, host: &'a dyn Assets) -> UiAssets<'a> {
        UiAssets {
            host,
            meshes: &self.meshes,
        }
    }
}

/// The scratch render texture shared by every UI run in a frame.
pub(super) fn scratch_id() -> RenderTextureId {
    RenderTextureId::from_bits(SCRATCH_BITS)
}

/// Groups consecutive runs whose screen rectangles do not overlap, preserving draw order.
fn run_batches(runs: &[&AtlasRun]) -> Vec<std::ops::Range<usize>> {
    let mut batches = Vec::new();
    let mut start = 0;
    for index in 0..runs.len() {
        if runs[start..index]
            .iter()
            .any(|earlier| rectangles_overlap(earlier.bounds, runs[index].bounds))
        {
            batches.push(start..index);
            start = index;
        }
    }
    if start < runs.len() {
        batches.push(start..runs.len());
    }
    batches
}

fn rectangles_overlap(left: [u32; 4], right: [u32; 4]) -> bool {
    let [left_x, left_y, left_width, left_height] = left;
    let [right_x, right_y, right_width, right_height] = right;
    left_x < right_x.saturating_add(right_width)
        && right_x < left_x.saturating_add(left_width)
        && left_y < right_y.saturating_add(right_height)
        && right_y < left_y.saturating_add(left_height)
}

/// The draws of `runs` with their owners, each run after the view and projection of its canvas
/// plane when the plane is not the one the pass was set up with.
fn run_inputs<'a>(runs: &'a [&AtlasRun]) -> Vec<(&'a OffscreenWork, Option<CanvasCamera>)> {
    let mut current = 1_f32;
    let mut work = Vec::new();
    for run in runs {
        if run.world_per_pixel.to_bits() != current.to_bits() {
            work.push((&run.projection, None));
            current = run.world_per_pixel;
        }
        work.extend(run.draws.iter().map(|draw| (draw, run.owner)));
    }
    work
}

/// The depthless view and projection of a scratch pass: screen pixels for an overlay, and for a
/// camera canvas the orthographic projection of its canvas camera, which gives one world unit
/// `1 / world_per_pixel` pixels. Vertices are mapped to pixels, so the draw's object-to-world
/// matrix scales them by `world_per_pixel` and the clip positions are the same either way.
fn screen_projection(screen: [u32; 2], world_per_pixel: f32) -> OffscreenWork {
    let [screen_width, screen_height] =
        screen.map(|side| f32::from(u16::try_from(side).unwrap_or(u16::MAX)));
    let projection = Mat4::from_translation(Vec3::new(-1.0, -1.0, 0.0))
        * Mat4::from_scale(Vec3::new(
            2.0 / (screen_width * world_per_pixel),
            2.0 / (screen_height * world_per_pixel),
            0.0,
        ));
    OffscreenWork::SetViewProjection {
        view: Mat4::IDENTITY.to_cols_array(),
        projection: projection.to_cols_array(),
    }
}

/// Sets up the scratch pass in screen coordinates. The target carries a 24-bit depth and
/// stencil attachment; `UiSchedule::append` clears depth and stencil once per frame, so
/// depth-testing passes read the far plane, as a depthless pass did.
fn scratch_setup(screen: [u32; 2]) -> [OffscreenWork; 3] {
    let [screen_width, screen_height] =
        screen.map(|side| f32::from(u16::try_from(side).unwrap_or(u16::MAX)));
    [
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(scratch_id())],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
        OffscreenWork::SetViewport {
            rect: [0.0, 0.0, screen_width, screen_height],
        },
        screen_projection(screen, 1.),
    ]
}

fn run_draws(run: &UiRun, mesh: u64, world_per_pixel: f32) -> Vec<OffscreenWork> {
    let bounds = run
        .bounds
        .map(|value| f32::from(u16::try_from(value).unwrap_or(u16::MAX)));
    let mut work = vec![OffscreenWork::EnableScissor { rect: bounds }];
    let [clip_x, clip_y, clip_width, clip_height] = run.clip;
    let clip = [clip_x, clip_y, clip_x + clip_width, clip_y + clip_height]
        .map(|value| f32::from(u16::try_from(value).unwrap_or(u16::MAX)));
    for (submesh, span) in (0_u32..).zip(&run.spans) {
        work.push(OffscreenWork::DrawMesh {
            mesh,
            matrix: Mat4::from_scale(Vec3::splat(world_per_pixel)).to_cols_array(),
            material: span.material.id,
            submesh,
            pass: -1,
            block: Some(Box::new(span_properties(clip, span.texture))),
            instances: 1,
        });
    }
    work
}

fn scratch_copies(run: &UiRun) -> (OffscreenWork, OffscreenWork) {
    let [x, y, width, height] = run.bounds;
    let screen = [x, y];
    let [atlas_x, atlas_y, _, _] = run.atlas;
    let atlas = [atlas_x, atlas_y];
    let copy = |source, source_origin, target, target_origin| OffscreenWork::CopyTextureRegion {
        source: TextureRef::Render(source),
        source_element: 0,
        source_mip: 0,
        source_origin,
        target: TargetRef::Render(target),
        target_element: 0,
        target_mip: 0,
        target_origin,
        extent: [width, height],
    };
    (
        copy(atlas_id(), atlas, scratch_id(), screen),
        copy(scratch_id(), screen, atlas_id(), atlas),
    )
}

/// Each span gets the run's clip and, for a stored image or a render texture, a main texture.
/// Both keep their rows bottom first, as the mesh's texture coordinates count them.
/// The UI projection has no clip planes, so the view layer leaves `_ProjectionParams` unset.
/// Supply its Y sign here before any material or global can provide the wrong row convention.
fn span_properties(clip: [f32; 4], texture: Option<UiTexture>) -> ShaderProperties {
    let mut block = ShaderProperties {
        vectors: vec![
            (CLIP_RECT.to_owned(), clip),
            (PROJECTION_PARAMS.to_owned(), DEPTHLESS_PROJECTION_PARAMS),
        ],
        ..ShaderProperties::default()
    };
    let bound = match texture {
        Some(UiTexture::Image(identity)) if identity >= FIRST_PLAYER_TEXTURE => {
            Some(TextureRef::Asset(identity))
        }
        Some(UiTexture::Target(id)) => Some(TextureRef::Render(id)),
        _ => None,
    };
    if let Some(texture) = bound {
        block.textures.push((
            MAIN_TEXTURE.to_owned(),
            TextureSlot {
                texture,
                ..TextureSlot::default()
            },
        ));
    }
    block
}

/// The mesh of a run: the draws of each span in the order the plan has them, a sub-mesh for each
/// span. A UI quad winds clockwise from its lower left corner, the engine's front face.
fn mesh_of(plan: &UiPresentation, run: &UiRun) -> MeshChannels {
    let mut vertices = UiVertices::default();
    let mut indices = Vec::new();
    let mut ranges = Vec::new();
    for span in &run.spans {
        let start = u32::try_from(indices.len()).unwrap_or(u32::MAX);
        for draw in &plan.draws[span.draws.clone()] {
            vertices.add(draw, &mut indices);
        }
        ranges.push(MeshRange {
            start,
            count: u32::try_from(indices.len()).unwrap_or(u32::MAX) - start,
            base_vertex: 0,
            topology: 0,
        });
    }
    let generation = vertices.generation(&indices);
    vertices.finish(generation, indices, ranges)
}

impl UiVertices {
    /// Adds the vertices of `draw` and the indices that wind its triangles clockwise.
    fn add(&mut self, draw: &UiDraw, indices: &mut Vec<u32>) {
        let first = self.count;
        if let Some(uv) = draw.triangle_uv {
            for corner in 0..3 {
                let vertex = draw
                    .corner_colors
                    .map_or([1.; 4], |colours| colours[corner]);
                let colour = canvas_colour_to_linear(vertex, draw.color);
                self.push(
                    draw.corners[corner],
                    colour,
                    uv[corner],
                    draw.extra_uv[corner],
                );
            }
            indices.extend([first, first + 1, first + 2]);
            return;
        }
        let [u0, v0, u1, v1] = draw.uv_rect;
        // Corners run lower left, lower right, upper right, upper left; the rectangle's
        // v counts from the top row.
        let uv = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        for corner in 0..4 {
            let vertex = draw
                .corner_colors
                .map_or([1.; 4], |colours| colours[corner]);
            let colour = canvas_colour_to_linear(vertex, draw.color);
            self.push(
                draw.corners[corner],
                colour,
                uv[corner],
                draw.extra_uv[corner],
            );
        }
        // Lower left, upper left, upper right; upper right, lower right, lower left.
        indices.extend([first, first + 3, first + 2, first + 2, first + 1, first]);
    }

    /// The plan's V counts from the top row; authored mesh V counts from the bottom.
    fn push(&mut self, position: [f32; 3], colour: [f32; 4], [u, v]: [f32; 2], extra: UiExtraUv) {
        self.push_native(position, colour, [u, 1. - v], extra);
    }
}

/// The assets of a UI frame: its run meshes, and the host's meshes and textures for the rest.
pub struct UiAssets<'a> {
    host: &'a dyn Assets,
    meshes: &'a BTreeMap<u64, MeshChannels>,
}

impl Assets for UiAssets<'_> {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        match self.meshes.get(&identity) {
            Some(mesh) => Ok((mesh.generation != known).then(|| mesh.clone())),
            None => self.host.mesh(identity, known),
        }
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        self.host.texture(identity, known)
    }

    fn sampler(&self, identity: u64) -> Result<Option<TextureSampler>, AssetError> {
        self.host.sampler(identity)
    }
}

#[cfg(test)]
mod vertex_tests {
    use super::super::ui_mesh::UiVertices;
    use worldrunner_world_simulation::ui::presentation::{UiDraw, UiDrawKind};

    #[test]
    fn run_mesh_modulates_a_corner_colour_before_decoding_rgb() {
        let draw = UiDraw {
            canvas_camera: None,
            kind: UiDrawKind::Graphic,
            depth_test: false,
            triangle_uv: None,
            corners: [[0.0, 0.0, 0.0]; 4],
            uv_rect: [0.0; 4],
            color: [0.8, 0.5, 0.25, 0.6],
            desaturation: 0.,
            gamma: 1.0,
            distance_field: None,
            corner_colors: Some([[0.5, 0.4, 0.8, 0.5]; 4]),
            extra_uv: Default::default(),
            texture: None,
            material: None,
            sorting_layer: 0,
            sorting_order: 0,
            hierarchy_order: 0,
            pop_of: None,
            clip_rect: [0; 4],
        };
        let mut vertices = UiVertices::default();
        vertices.add(&draw, &mut Vec::new());
        let mesh = vertices.finish(1, Vec::new(), Vec::new());
        let colours = &mesh
            .channels
            .iter()
            .find(|channel| channel.number == 3)
            .unwrap()
            .data;

        let expected = [0.132_868_33, 0.033_104_762, 0.033_104_762, 0.3];
        assert_eq!(&colours[..4], &expected);
        assert_eq!(&colours[4..8], &expected);
        assert_eq!(&colours[8..12], &expected);
        assert_eq!(&colours[12..], &expected);
    }
}

#[cfg(test)]
mod tests {
    use super::canvas_colour_to_linear;

    #[test]
    fn ui_vertex_colour_decodes_rgb_and_preserves_alpha() {
        let actual =
            canvas_colour_to_linear([24.0 / 255.0, 16.0 / 255.0, 14.0 / 255.0, 0.5], [1.; 4]);
        assert!((actual[0] - 0.0091).abs() < 0.0001);
        assert!((actual[1] - 0.0052).abs() < 0.0001);
        assert!((actual[2] - 0.0044).abs() < 0.0001);
        assert!((actual[3] - 0.5).abs() < f32::EPSILON);
    }
}
