//! Packing governed geometry into GPU buffers.
//!
//! The scene domain stores coordinates as exact integers — millimetres for
//! positions, millionths for directions, texture coordinates and scale — so
//! that composition is reproducible and comparable. GPUs consume `f32`. This
//! module performs that conversion in one place, and nowhere else.
//!
//! # Why `f32` metres is enough
//!
//! An `f32` carries a 24-bit mantissa, so its resolution at magnitude `m` is
//! about `m * 2^-23`. Working in metres, a vertex ten kilometres from the
//! origin resolves to roughly 1.2 mm, and one at a hundred kilometres to
//! 12 mm. The authored world is far smaller than the first of those bounds, so
//! plain world-space `f32` is exact enough that no camera-relative rebasing is
//! needed. Recording the bound matters more than the conclusion: if the world
//! ever grows past it, the symptom is vertices visibly crawling as the camera
//! moves, and this comment is the place that predicts it.
//!
//! # Why there is no normal matrix
//!
//! The vertex shader derives the inverse transpose from the packed linear
//! basis. No second matrix or extra instance bytes are required.
//!
//! # Why billboard mode travels per vertex
//!
//! Billboard orientation is evaluated using the main camera in both colour
//! and shadow passes. The authored policy belongs to a mesh level, so storing
//! it with that level's vertices lets LOD selection change policy without
//! rewriting retained instance transforms.

use glam::{Mat4, Vec3};
use thiserror::Error;
use worldrunner_render_plan::{BillboardPolicy, SceneMeshLod, SceneTransform, SceneVertex};

/// Millimetres in one metre.
const MILLIMETERS_PER_METER: f64 = 1_000.0;

/// Micro-units in one whole unit.
const MICRO_SCALE: f64 = 1_000_000.0;

/// Frames with sin(angle) <= 1e-6 are unusable at f32 precision, regardless of scale.
const MIN_FRAME_SINE: f32 = 1e-6;

/// Bytes occupied by one packed vertex, as a buffer length.
pub(crate) const VERTEX_BYTES: usize = 56;

/// Bytes occupied by one packed instance, as a buffer length.
pub(crate) const INSTANCE_BYTES: usize = 96;

/// Bytes occupied by one packed vertex: position, normal, UV, billboard mode, AO and optional tangent.
pub const VERTEX_STRIDE: u64 = VERTEX_BYTES as u64;

/// Bytes occupied by a standalone packed transform and tint, as a buffer length.
const STANDALONE_INSTANCE_BYTES: usize = 80;

/// Bytes occupied by a standalone packed transform and tint.
pub const INSTANCE_STRIDE: u64 = STANDALONE_INSTANCE_BYTES as u64;
pub(crate) const DRAW_INSTANCE_STRIDE: u64 = INSTANCE_BYTES as u64;

pub(crate) const UNLIT_TINT_LOCATION: u32 = 13;

/// Billboard mode for geometry drawn exactly as authored.
///
/// [`BillboardPolicy::CrossQuads`] shares this code rather than taking one of
/// its own: crossed quads earn their approximation precisely by *not* turning,
/// so the renderer has nothing to do for them beyond drawing the authored
/// geometry. Distinguishing the two here would imply a difference the vertex
/// stage does not have.
pub const BILLBOARD_FIXED: u32 = 0;

/// Billboard mode for a card that pivots about the scene's vertical axis.
pub const BILLBOARD_YAW_LOCKED: u32 = 1;

/// Billboard mode for a card that faces the camera on every axis.
pub const BILLBOARD_SPHERICAL: u32 = 2;

/// Governed geometry could not be packed for the GPU.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum GeometryError {
    /// Tangents must define a direction independent of the normal and a signed frame.
    #[error("vertex {index} has an invalid tangent frame")]
    InvalidTangent { index: usize },
    /// A dimensioned card cannot be scaled from a flat or collapsed authored extent.
    #[error("card geometry must have nonzero horizontal and vertical extent")]
    DegenerateCardExtent,
    /// A vertex normal had no direction.
    #[error("vertex {index} has a zero-length normal, which has no direction to shade with")]
    DegenerateNormal {
        /// Index of the offending vertex within its LOD.
        index: usize,
    },
}

/// Packs one mesh LOD's vertices into a GPU vertex buffer.
///
/// # Errors
///
/// Returns [`GeometryError::DegenerateNormal`] when a vertex normal is zero.
/// Normalising such a normal yields `NaN`, and `NaN` spreads through every
/// lighting term that touches it, so the visible result is a black or garbage
/// surface far from the data that caused it. Substituting an arbitrary
/// direction would hide the authoring fault behind plausible shading instead.
pub fn pack_vertices(lod: &SceneMeshLod) -> Result<Vec<u8>, GeometryError> {
    let vertices = lod.vertices();
    let normal_scale = cards::normal_scale(lod)?;
    let mut bytes = Vec::with_capacity(vertices.len() * VERTEX_BYTES);
    for (index, vertex) in card_vertices(lod)?.enumerate() {
        pack_vertex(&vertex, normal_scale, index, &mut bytes)?;
        let mode = billboard_mode(lod.billboard());
        let coverage = lod
            .card()
            .map_or(0, |card| (1_000_000 - card.coverage_micro()) << 2);
        bytes.extend_from_slice(&(mode | coverage).to_le_bytes());
        let ao = lod
            .vertex_occlusion_micro()
            .map_or(1_000_000, |values| values[index]);
        push_f32(&mut bytes, narrow(f64::from(ao) / MICRO_SCALE));
        pack_tangent(&vertex, normal_scale, index, &mut bytes)?;
    }
    Ok(bytes)
}

/// Appends one packed vertex to a buffer.
fn pack_vertex(
    vertex: &SceneVertex,
    normal_scale: Vec3,
    index: usize,
    bytes: &mut Vec<u8>,
) -> Result<(), GeometryError> {
    let position = millimeters_to_meters(vertex.position_millimeters);
    let normal = Vec3::new(
        micro_to_unit(vertex.normal_micro[0]),
        micro_to_unit(vertex.normal_micro[1]),
        micro_to_unit(vertex.normal_micro[2]),
    );
    let normal = (normal * normal_scale)
        .try_normalize()
        .ok_or(GeometryError::DegenerateNormal { index })?;

    push_vec3(bytes, position);
    push_vec3(bytes, normal);
    // Texture coordinates are deliberately not clamped into the unit square:
    // tiled surfaces address themselves with coordinates well beyond it, and
    // clamping would collapse the repeat into a single stretched texel.
    push_f32(bytes, micro_to_unit(vertex.texcoord_micro[0]));
    push_f32(bytes, micro_to_unit(vertex.texcoord_micro[1]));
    Ok(())
}

fn pack_tangent(
    vertex: &SceneVertex,
    normal_scale: Vec3,
    index: usize,
    bytes: &mut Vec<u8>,
) -> Result<(), GeometryError> {
    let Some([x, y, z, w]) = vertex.tangent_micro else {
        bytes.extend_from_slice(&[0; 16]);
        return Ok(());
    };
    let invalid = GeometryError::InvalidTangent { index };
    if w != -1_000_000 && w != 1_000_000 {
        return Err(invalid);
    }
    let normal = Vec3::from_array(vertex.normal_micro.map(micro_to_unit));
    let tangent = Vec3::new(micro_to_unit(x), micro_to_unit(y), micro_to_unit(z));
    let tangent_direction = tangent.try_normalize().ok_or(invalid)?;
    // Test authored directions before the fit can make a parallel pair appear independent.
    if normal.normalize().cross(tangent_direction).length_squared()
        <= MIN_FRAME_SINE * MIN_FRAME_SINE
    {
        return Err(invalid);
    }
    let normal = (normal * normal_scale).normalize();
    let tangent = tangent / normal_scale;
    let tangent = (tangent - normal * normal.dot(tangent))
        .try_normalize()
        .ok_or(invalid)?;
    push_vec3(bytes, tangent);
    push_f32(bytes, micro_to_unit(w));
    Ok(())
}

/// Packs one mesh LOD's indices into a GPU index buffer.
#[must_use]
pub fn pack_indices(lod: &SceneMeshLod) -> Vec<u8> {
    let indices = lod.indices();
    let mut bytes = Vec::with_capacity(indices.len() * 4);
    for index in indices {
        bytes.extend_from_slice(&index.to_le_bytes());
    }
    bytes
}

/// Builds the model matrix that places a mesh in the scene.
///
/// The matrix stays in the scene's native Z-up frame. The single change to a
/// Y-up basis happens at the view level; applying it here as well would apply
/// it twice, and applying it here *instead* would leave mesh vertices in one
/// frame and their placements in another — the standard way to ship a world
/// that is mirrored in a manner nobody can localise.
#[must_use]
pub fn model_matrix(transform: &SceneTransform) -> Mat4 {
    worldrunner_render_plan::picking::model_matrix(transform)
}

/// Packs a model matrix and neutral tint into instance bytes.
///
/// The matrix is column-major.
#[must_use]
pub fn pack_instance(transform: &SceneTransform) -> Vec<u8> {
    pack_model(model_matrix(transform), STANDALONE_INSTANCE_BYTES)
}

pub(crate) fn max_column_length(model: Mat4) -> f32 {
    model
        .x_axis
        .truncate()
        .length()
        .max(model.y_axis.truncate().length())
        .max(model.z_axis.truncate().length())
}

// The maximum row sum of |A^T A| bounds the squared spectral norm.
pub(crate) fn linear_stretch(model: Mat4) -> f32 {
    let [a, b, c] = [model.x_axis, model.y_axis, model.z_axis].map(glam::Vec4::truncate);
    [a, b, c]
        .map(|axis| axis.dot(a).abs() + axis.dot(b).abs() + axis.dot(c).abs())
        .into_iter()
        .fold(0.0, f32::max)
        .sqrt()
}

pub(crate) fn pack_model_instance(matrix: Mat4) -> Vec<u8> {
    pack_model(matrix, INSTANCE_BYTES)
}

fn pack_model(matrix: Mat4, stride: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(stride);
    for column in matrix.to_cols_array() {
        push_f32(&mut bytes, column);
    }
    for _ in 0..4 {
        push_f32(&mut bytes, 1.0);
    }
    bytes.resize(stride, 0);
    bytes
}

pub(crate) fn pack_object(object: worldrunner_render_plan::SceneObject) -> Vec<u8> {
    let mut bytes = pack_model_instance(model_matrix(object.transform()));
    if let Some(band) = object.fade() {
        let [start, end] = fade_band_meters(band);
        bytes[12..16].copy_from_slice(&start.to_le_bytes());
        bytes[28..32].copy_from_slice(&end.to_le_bytes());
    }
    if let Some(scale) = object.lod_distance_scale_millionths() {
        let scale = narrow(f64::from(scale) / MICRO_SCALE);
        bytes[44..48].copy_from_slice(&scale.to_le_bytes());
    }
    tint_instance(&mut bytes, object.tint());
    bytes[92..96].copy_from_slice(&object.light_layer_mask().to_le_bytes());
    if let Some(shape) = object.foliage_wind_shape() {
        let [axial, radial] = shape.extents_millimeters();
        let wind = foliage_parameters(axial, radial, shape.strength_micro());
        for (value, word) in wind.into_iter().zip(bytes[80..92].chunks_exact_mut(4)) {
            word.copy_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

#[expect(
    clippy::cast_precision_loss,
    reason = "quantized wind inputs become GPU floats"
)]
pub(crate) fn foliage_parameters(axial_mm: u32, radial_mm: u32, strength_micro: u32) -> [f32; 3] {
    [
        axial_mm as f32 / 1000.0,
        radial_mm as f32 / 1000.0,
        strength_micro as f32 / 1_000_000.0,
    ]
}

pub(crate) fn fade_band_meters(band: worldrunner_render_plan::SceneFadeBand) -> [f32; 2] {
    let endpoints = band.millimeters();
    let [start, end] = endpoints.map(|value| millimeter_to_meter(i64::from(value)));
    // Mark authored steps before float conversion can collapse a positive width.
    // Nonzero markers preserve origin-step ownership on every shader backend.
    if endpoints[0] == endpoints[1] {
        return [if band.terminal() { -2.0 } else { -1.0 }, end];
    }
    [start, if band.terminal() { -end } else { end }]
}

pub(crate) fn tint_instance(bytes: &mut [u8], tint: worldrunner_render_plan::SceneTint) {
    assert_eq!(bytes.len(), INSTANCE_BYTES);
    for (index, channel) in tint.channels().into_iter().enumerate() {
        let value = narrow(f64::from(channel) / MICRO_SCALE);
        bytes[64 + index * 4..68 + index * 4].copy_from_slice(&value.to_le_bytes());
    }
}

/// Maps a governed billboard policy to the code the vertex stage branches on.
///
/// The mapping is exhaustive on purpose: adding a policy to the domain should
/// fail to compile here rather than silently fall through to a default, which
/// would render the new kind as ordinary geometry and look merely wrong.
#[must_use]
pub const fn billboard_mode(billboard: Option<BillboardPolicy>) -> u32 {
    match billboard {
        None | Some(BillboardPolicy::CrossQuads) => BILLBOARD_FIXED,
        Some(BillboardPolicy::YawLocked) => BILLBOARD_YAW_LOCKED,
        Some(BillboardPolicy::Spherical) => BILLBOARD_SPHERICAL,
    }
}

/// Describes the packed vertex layout to `wgpu`.
#[must_use]
pub const fn vertex_attributes() -> [wgpu::VertexAttribute; 6] {
    [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32,
            offset: 32,
            shader_location: 8,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 36,
            shader_location: 7,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 40,
            shader_location: 11,
        },
    ]
}

/// Describes the packed instance layout to `wgpu`.
#[must_use]
pub const fn instance_attributes() -> [wgpu::VertexAttribute; 5] {
    [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 0,
            shader_location: 3,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16,
            shader_location: 4,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 32,
            shader_location: 5,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 48,
            shader_location: 6,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 64,
            shader_location: 10,
        },
    ]
}

pub(crate) const fn draw_instance_attributes() -> [wgpu::VertexAttribute; 6] {
    let [x, y, z, t, tint] = instance_attributes();
    [
        x,
        y,
        z,
        t,
        tint,
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32x4,
            offset: INSTANCE_STRIDE,
            shader_location: 9,
        },
    ]
}

/// Describes the previous-frame model matrix of velocity pipelines, at the free locations 12..15.
///
/// The buffer has the instance layout, so the w lanes of the first three columns hold the current
/// fade band and LOD scale; the shader reads only the xyz lanes of the previous transform.
#[must_use]
pub const fn previous_instance_attributes() -> [wgpu::VertexAttribute; 4] {
    const fn column(index: u32) -> wgpu::VertexAttribute {
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: index as u64 * 16,
            shader_location: 12 + index,
        }
    }
    [column(0), column(1), column(2), column(3)]
}

/// Appends a vector as three little-endian `f32`s.
pub(crate) fn push_vec3(bytes: &mut Vec<u8>, value: Vec3) {
    push_f32(bytes, value.x);
    push_f32(bytes, value.y);
    push_f32(bytes, value.z);
}

/// Appends one little-endian `f32`.
///
/// Written out by hand because the workspace forbids `unsafe`, so a packed
/// buffer cannot be reinterpreted from a struct.
pub(crate) fn push_f32(bytes: &mut Vec<u8>, value: f32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

/// Converts a millimetre triple to metres.
pub(crate) fn millimeters_to_meters(value: [i64; 3]) -> Vec3 {
    Vec3::new(
        millimeter_to_meter(value[0]),
        millimeter_to_meter(value[1]),
        millimeter_to_meter(value[2]),
    )
}

/// Converts whole millimetres to metres.
#[expect(
    clippy::cast_precision_loss,
    reason = "the f64 intermediate is exact for every magnitude the authored world reaches"
)]
pub(crate) fn millimeter_to_meter(value: i64) -> f32 {
    narrow(value as f64 / MILLIMETERS_PER_METER)
}

/// Converts micro-units to whole units.
#[expect(
    clippy::cast_precision_loss,
    reason = "micro-unit ratios are far below the magnitude where f64 loses integers"
)]
pub(crate) fn micro_to_unit(value: i64) -> f32 {
    narrow(value as f64 / MICRO_SCALE)
}

/// Narrows to the width the GPU consumes.
#[expect(
    clippy::cast_possible_truncation,
    reason = "narrowing to f32 is the entire purpose of this conversion"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests;

mod cards;
pub(crate) use cards::card_vertices;

/// The preceding LOD fills the exact complement of an authored card mask.
pub(crate) fn pack_transition(
    lod: &SceneMeshLod,
    coverage_micro: u32,
) -> Result<Vec<u8>, GeometryError> {
    let mut bytes = pack_vertices(lod)?;
    for vertex in bytes.chunks_exact_mut(VERTEX_BYTES) {
        let mode = u32::from_le_bytes(vertex[32..36].try_into().expect("mode")) & 3;
        let flags = mode | ((1_000_000 - coverage_micro) << 2) | (1 << 31);
        vertex[32..36].copy_from_slice(&flags.to_le_bytes());
    }
    Ok(bytes)
}
