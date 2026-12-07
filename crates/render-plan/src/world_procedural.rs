//! Bounded, ordered world-space draws for the forward frame.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldProceduralVertex {
    /// World position in metres, in the renderer's right-handed Z-up scene space.
    pub position_m: [f32; 3],
    /// Straight-alpha colour. RGB is sRGB; alpha is linear.
    pub srgb_rgba: [u8; 4],
    /// Unsigned normalized UV. The untextured materials do not sample it.
    pub uv: [u16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WorldProceduralMaterial {
    /// Source-alpha blending and a hard less-equal depth test.
    AlphaDepthTested,
    /// Source-alpha blending. Foreground keeps its alpha; behind scene depth it
    /// fades linearly to zero over this many metres of view-space depth.
    AlphaSoftOcclusion { fade_distance_m: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldProceduralDraw {
    pub vertices: Range<u32>,
    pub material: WorldProceduralMaterial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorldProceduralError {
    #[error("procedural geometry must contain complete nonempty triangles")]
    TriangleList,
    #[error("procedural positions must be finite")]
    Position,
    #[error("soft occlusion distance must be finite and positive")]
    FadeDistance,
    #[error("procedural frame budget exceeded")]
    Budget,
}

pub const MAX_VERTICES: usize = 262_144;
pub const MAX_DRAWS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldProceduralFrame {
    vertices: Vec<WorldProceduralVertex>,
    draws: Vec<WorldProceduralDraw>,
}

impl WorldProceduralFrame {
    pub fn vertices(&self) -> &[WorldProceduralVertex] {
        &self.vertices
    }
    pub fn draws(&self) -> &[WorldProceduralDraw] {
        &self.draws
    }
    /// Appends a non-indexed triangle list. Draw order is insertion order.
    /// Errors leave the frame unchanged. Neither material writes depth or culls faces.
    pub fn submit(
        &mut self,
        vertices: &[WorldProceduralVertex],
        material: WorldProceduralMaterial,
    ) -> Result<(), WorldProceduralError> {
        if vertices.is_empty() || !vertices.len().is_multiple_of(3) {
            return Err(WorldProceduralError::TriangleList);
        }
        if self.draws.len() == MAX_DRAWS || vertices.len() > MAX_VERTICES - self.vertices.len() {
            return Err(WorldProceduralError::Budget);
        }
        if let WorldProceduralMaterial::AlphaSoftOcclusion { fade_distance_m } = material
            && (!fade_distance_m.is_finite() || fade_distance_m <= 0.0)
        {
            return Err(WorldProceduralError::FadeDistance);
        }
        if !vertices
            .iter()
            .flat_map(|vertex| vertex.position_m)
            .all(f32::is_finite)
        {
            return Err(WorldProceduralError::Position);
        }
        let start = u32::try_from(self.vertices.len()).expect("bounded vertex count");
        self.vertices.extend_from_slice(vertices);
        let end = u32::try_from(self.vertices.len()).expect("bounded vertex count");
        self.draws.push(WorldProceduralDraw {
            vertices: start..end,
            material,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
