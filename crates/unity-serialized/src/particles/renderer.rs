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
    /// A `ParticleSystemRenderMode` value.
    pub render_mode: u8,
    /// Meaning unknown.
    pub unknown_renderer_values_f: [u8; 2],
    /// Meaning unknown.
    pub unknown_renderer_value_a: u8,
    pub min_particle_size: f32,
    pub max_particle_size: f32,
    pub camera_velocity_scale: f32,
    pub velocity_scale: f32,
    pub length_scale: f32,
    pub sorting_fudge: f32,
    /// Meaning unknown.
    pub unknown_renderer_value_g: f32,
    /// Meaning unknown.
    pub unknown_renderer_value_h: f32,
    /// A `ParticleSystemRenderSpace` value.
    pub alignment: i32,
    pub pivot: [f32; 3],
    /// Meaning unknown.
    pub unknown_renderer_values_b: [f32; 3],
    /// Meaning unknown.
    pub unknown_renderer_value_c: u32,
    /// Meaning unknown.
    pub unknown_renderer_value_d: f32,
    /// Meaning unknown.
    pub unknown_renderer_value_e: f32,
    /// A byte list padded to four bytes.
    pub vertex_streams: Vec<u8>,
    /// Meaning unknown.
    pub unknown_between_streams: u32,
    /// A byte list padded to four bytes. Meaning unknown.
    pub unknown_byte_list_after_streams: Vec<u8>,
    pub meshes: Vec<PPtr>,
    pub mesh_weights: [f32; 4],
}

impl Layout for ParticleSystemRenderer {
    const CLASS: ClassId = ClassId::PARTICLE_SYSTEM_RENDERER;

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let renderer = Renderer::read(r)?;
        let render_mode = r.u8()?;
        let unknown_renderer_values_f = r.bytes()?;
        let unknown_renderer_value_a = r.u8()?;
        r.align()?;
        let min_particle_size = r.f32()?;
        let max_particle_size = r.f32()?;
        let camera_velocity_scale = r.f32()?;
        let velocity_scale = r.f32()?;
        let length_scale = r.f32()?;
        let sorting_fudge = r.f32()?;
        let unknown_renderer_value_g = r.f32()?;
        let unknown_renderer_value_h = r.f32()?;
        let alignment = r.i32()?;
        let pivot = r.floats()?;
        let unknown_renderer_values_b = r.floats()?;
        let unknown_renderer_value_c = r.u32()?;
        let unknown_renderer_value_d = r.f32()?;
        let unknown_renderer_value_e = r.f32()?;
        let vertex_streams = read_byte_list(r)?;
        let unknown_between_streams = r.u32()?;
        let unknown_byte_list_after_streams = read_byte_list(r)?;
        let mut meshes = Vec::with_capacity(4);
        for _ in 0..4 {
            meshes.push(r.pptr()?);
        }
        let mesh_weights = r.floats()?;
        Ok(Self {
            renderer,
            render_mode,
            unknown_renderer_values_f,
            unknown_renderer_value_a,
            min_particle_size,
            max_particle_size,
            camera_velocity_scale,
            velocity_scale,
            length_scale,
            sorting_fudge,
            unknown_renderer_value_g,
            unknown_renderer_value_h,
            alignment,
            pivot,
            unknown_renderer_values_b,
            unknown_renderer_value_c,
            unknown_renderer_value_d,
            unknown_renderer_value_e,
            vertex_streams,
            unknown_between_streams,
            unknown_byte_list_after_streams,
            meshes,
            mesh_weights,
        })
    }
}

fn read_byte_list(r: &mut ObjectReader<'_>) -> Result<Vec<u8>, SerializedError> {
    let len = r.count("vertex stream", 1)?;
    let mut bytes = Vec::with_capacity(len);
    for _ in 0..len {
        bytes.push(r.u8()?);
    }
    r.align()?;
    Ok(bytes)
}
