//! The `ParticleSystemRenderer` layout: the shared `Renderer` fields, then the particle
//! drawing fields. Fields whose meaning the data does not establish keep a neutral name and
//! a comment saying so.

use crate::{
    ClassId, SerializedError,
    graphics::Renderer,
    object::{Layout, ObjectReader, PPtr},
};

#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSystemRenderer {
    pub renderer: Renderer,
    pub enabled: bool,
    /// A `ParticleSystemRenderMode` value.
    pub render_mode: u8,
    /// Meaning unknown.
    pub unknown_149_150: [u8; 2],
    /// Meaning unknown.
    pub sort_mode: u8,
    pub min_particle_size: f32,
    pub max_particle_size: f32,
    pub camera_velocity_scale: f32,
    pub velocity_scale: f32,
    pub length_scale: f32,
    pub sorting_fudge: f32,
    /// Meaning unknown.
    pub unknown_176: f32,
    /// Meaning unknown.
    pub unknown_180: f32,
    /// A `ParticleSystemRenderSpace` value.
    pub alignment: i32,
    pub pivot: [f32; 3],
    /// Meaning unknown.
    pub unknown_188_flip: [f32; 3],
    /// Meaning unknown.
    pub unknown_212: u32,
    /// Meaning unknown.
    pub unknown_216: f32,
    /// Meaning unknown.
    pub unknown_220: f32,
    /// Vertex stream byte lists, one per stream, padded to four bytes.
    pub vertex_streams: Vec<Vec<u8>>,
    /// Meaning unknown.
    pub unknown_between_streams: u32,
    pub second_vertex_streams: Vec<Vec<u8>>,
    pub meshes: Vec<PPtr>,
    pub mesh_weights: [f32; 4],
}

impl Layout for ParticleSystemRenderer {
    const CLASS: ClassId = ClassId::PARTICLE_SYSTEM_RENDERER;

    fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(SerializedError::InvalidEnum {
            what: "particle layout",
            value: 0,
        })
    }
}
