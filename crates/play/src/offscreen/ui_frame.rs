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
use worldrunner_disunity_runtime::{MeshChannel, MeshChannels, MeshRange};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, RenderTextureId, ShaderProperties, TargetRef,
    TextureRef, TextureSlot, WorldRenderTexture, WorldSampler, dimension,
};
use worldrunner_world_simulation::ui::{
    UiExtraUv, UiTexture,
    presentation::{CanvasCamera, UiDraw, UiLayers, UiPresentation, UiRun},
};

use super::assets::{AssetError, Assets};
use super::builtins::{DEPTHLESS_PROJECTION_PARAMS, PROJECTION_PARAMS};
use crate::player_textures::FIRST_PLAYER_TEXTURE;
use worldrunner_disunity_runtime::{PlayerTexture, TextureSampler};

/// The slot a world never gives a render texture, with the generation 1 of a first one.
const ATLAS_BITS: u64 = (1 << 32) | 0xFFFF_FFFF;
const SCRATCH_BITS: u64 = (1 << 32) | 0xFFFF_FFFE;
/// The identity of the first run's mesh. Engine meshes are named from `1 << 41` up.
const FIRST_MESH: u64 = 1 << 62;
/// The `GraphicsFormat` of 8-bit RGBA in sRGB, the format of every screen.
const ATLAS_FORMAT: u32 = 4;
/// The vertex channel numbers of the colour and of the first and second texture coordinate sets.
const COLOUR: u32 = 3;
const TEXTURE_COORDINATES: u32 = 4;
const SECOND_TEXTURE_COORDINATES: u32 = 5;
/// The property a UI shader samples its draw's image through.
const MAIN_TEXTURE: &str = "_MainTex";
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
            runs.push(AtlasRun {
                owner: plan.draws[run.draws.start].canvas_camera,
                material: run.spans[0].material.id,
                bounds: run.bounds,
                draws: run_draws(run, identity),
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
            scratch_setup: scratch_setup(screen),
            meshes,
        })
    }

    /// The size of the atlas the work draws into, in pixels.
    #[must_use]
    pub fn atlas_size(&self) -> [u32; 2] {
        [self.atlas.width, self.atlas.height]
    }

    /// Registers the atlas without changing the original work ordinals.
    pub fn register(&self, snapshot: &mut GraphicsSnapshot) {
        snapshot.render_textures.insert(atlas_id(), self.atlas);
        snapshot.render_textures.insert(scratch_id(), self.scratch);
    }

    pub(super) fn work(&self) -> impl Iterator<Item = &OffscreenWork> {
        self.runs.iter().flat_map(|run| &run.draws)
    }

    /// Share scratch passes only among runs already assigned the same draw position and globals.
    pub(super) fn scratch_work<'a>(
        &'a self,
        runs: &'a [&AtlasRun],
    ) -> impl Iterator<Item = &'a OffscreenWork> {
        run_batches(runs).into_iter().flat_map(move |batch| {
            let runs = &runs[batch];
            // Seed the blend destinations from the atlas, including any earlier batch's writes.
            runs.iter()
                .map(|run| &run.copy_in)
                .chain(&self.scratch_setup)
                .chain(runs.iter().flat_map(|run| &run.draws))
                .chain(std::iter::once(&OffscreenWork::DisableScissor))
                .chain(runs.iter().map(|run| &run.copy_out))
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

/// Sets up a depthless scratch pass in screen coordinates.
fn scratch_setup(screen: [u32; 2]) -> [OffscreenWork; 3] {
    let [screen_width, screen_height] =
        screen.map(|side| f32::from(u16::try_from(side).unwrap_or(u16::MAX)));
    let projection = Mat4::from_translation(Vec3::new(-1.0, -1.0, 0.0))
        * Mat4::from_scale(Vec3::new(2.0 / screen_width, 2.0 / screen_height, 0.0));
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
        OffscreenWork::SetViewProjection {
            view: Mat4::IDENTITY.to_cols_array(),
            projection: projection.to_cols_array(),
        },
    ]
}

fn run_draws(run: &UiRun, mesh: u64) -> Vec<OffscreenWork> {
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
            matrix: Mat4::IDENTITY.to_cols_array(),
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

/// Each span gets the run's clip and, when the player stored its image, a main texture.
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
    if let Some(UiTexture::Image(identity)) = texture
        && identity >= FIRST_PLAYER_TEXTURE
    {
        block.textures.push((
            MAIN_TEXTURE.to_owned(),
            TextureSlot {
                texture: TextureRef::Asset(identity),
                ..TextureSlot::default()
            },
        ));
    }
    block
}

/// The mesh of a run: the draws of each span in the order the plan has them, a sub-mesh for each
/// span. A UI quad winds clockwise from its lower left corner, the engine's front face.
fn mesh_of(plan: &UiPresentation, run: &UiRun) -> MeshChannels {
    let mut vertices = Vertices::default();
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
    MeshChannels {
        generation: vertices.generation(&indices),
        vertex_count: vertices.count,
        channels: vec![
            MeshChannel {
                number: 0,
                dimension: 3,
                data: vertices.positions,
            },
            MeshChannel {
                number: COLOUR,
                dimension: 4,
                data: vertices.colours,
            },
            MeshChannel {
                number: TEXTURE_COORDINATES,
                dimension: 4,
                data: vertices.coordinates,
            },
            MeshChannel {
                number: SECOND_TEXTURE_COORDINATES,
                dimension: 4,
                data: vertices.second_coordinates,
            },
        ],
        indices,
        ranges,
    }
}

#[derive(Default)]
struct Vertices {
    count: u32,
    positions: Vec<f32>,
    colours: Vec<f32>,
    coordinates: Vec<f32>,
    second_coordinates: Vec<f32>,
}

impl Vertices {
    /// Adds the vertices of `draw` and the indices that wind its triangles clockwise.
    fn add(&mut self, draw: &UiDraw, indices: &mut Vec<u32>) {
        let first = self.count;
        if let Some(uv) = draw.triangle_uv {
            for corner in 0..3 {
                let colour = draw.corner_colors.map_or_else(
                    || ui_colour_to_linear(draw.color),
                    |colours| modulate(draw.color, colours[corner]),
                );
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
            let colour = draw.corner_colors.map_or_else(
                || ui_colour_to_linear(draw.color),
                |colours| modulate(draw.color, colours[corner]),
            );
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

    /// One vertex. The texture coordinates of the plan count from the top row; the engine's
    /// count from the bottom row. The other components the game set are the game's own values.
    fn push(&mut self, position: [f32; 3], colour: [f32; 4], uv: [f32; 2], extra: UiExtraUv) {
        self.count += 1;
        self.positions.extend(position);
        self.colours.extend(colour);
        self.coordinates
            .extend([uv[0], 1.0 - uv[1], extra.uv0_zw[0], extra.uv0_zw[1]]);
        self.second_coordinates.extend(extra.uv1);
    }

    /// A number that differs whenever the mesh does, so that the adapter uploads the mesh again
    /// when its draws change and keeps the upload while they do not. Never zero, which is the
    /// generation of a mesh no frame has seen.
    fn generation(&self, indices: &[u32]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for value in self
            .positions
            .iter()
            .chain(&self.colours)
            .chain(&self.coordinates)
            .chain(&self.second_coordinates)
        {
            value.to_bits().hash(&mut hasher);
        }
        indices.hash(&mut hasher);
        hasher.finish().max(1)
    }
}

/// The authored vertex colour is the gamma-space product of the graphic colour and the corner
/// colour, so the product is decoded once.
fn modulate(left: [f32; 4], right: [f32; 4]) -> [f32; 4] {
    ui_colour_to_linear(std::array::from_fn(|channel| {
        left[channel] * right[channel]
    }))
}

fn ui_colour_to_linear(colour: [f32; 4]) -> [f32; 4] {
    let decode = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    [
        decode(colour[0]),
        decode(colour[1]),
        decode(colour[2]),
        colour[3],
    ]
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
    use super::Vertices;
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
            clip_rect: [0; 4],
        };
        let mut vertices = Vertices::default();
        vertices.add(&draw, &mut Vec::new());

        let expected = [0.132_868_33, 0.033_104_762, 0.033_104_762, 0.3];
        assert_eq!(&vertices.colours[..4], &expected);
        assert_eq!(&vertices.colours[4..8], &expected);
        assert_eq!(&vertices.colours[8..12], &expected);
        assert_eq!(&vertices.colours[12..], &expected);
    }
}

#[cfg(test)]
mod tests {
    use super::ui_colour_to_linear;

    #[test]
    fn ui_vertex_colour_decodes_rgb_and_preserves_alpha() {
        let actual = ui_colour_to_linear([24.0 / 255.0, 16.0 / 255.0, 14.0 / 255.0, 0.5]);
        assert!((actual[0] - 0.0091).abs() < 0.0001);
        assert!((actual[1] - 0.0052).abs() < 0.0001);
        assert!((actual[2] - 0.0044).abs() < 0.0001);
        assert!((actual[3] - 0.5).abs() < f32::EPSILON);
    }
}
