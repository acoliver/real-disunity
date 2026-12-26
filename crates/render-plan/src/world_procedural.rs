//! Bounded, ordered world-space draws for the forward frame.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldProceduralVertex {
    /// World position in metres, in the renderer's right-handed Z-up scene space.
    pub position_m: [f32; 3],
    /// Straight-alpha colour bytes; RGB interpretation depends on the material and alpha is linear.
    pub srgb_rgba: [u8; 4],
    /// Unsigned normalized UV.
    pub uv: [u16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldProceduralTopology {
    TriangleList,
    LineList,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WorldProceduralMaterial {
    /// Source-alpha blending with a less-equal depth test; no depth writes or culling.
    AlphaDepthTested,
    /// Source-alpha blending without a depth test; no depth writes, culling or fade.
    AlphaIgnoringDepth,
    /// Source-alpha blending with linear fade behind scene depth over this distance in metres.
    AlphaSoftOcclusion {
        /// Positive fade distance in metres.
        fade_distance_m: f32,
    },
    /// World-space grid lines blended over a rounded-square UV glow.
    CellGrid {
        /// Positive linear fade distance behind scene depth, in metres.
        fade_distance_m: f32,
        /// Multiplier for the grid glow, in the unit interval.
        glow_opacity: f32,
        /// Positive exponent for the rounded-square UV glow.
        glow_falloff: f32,
        /// Positive exponent shaping the rounded-square UV boundary.
        glow_feather: f32,
        /// Positive world-space grid line width, in metres.
        line_thickness_m: f32,
        /// Positive world-space distance between grid lines, in metres.
        spacing_m: f32,
        /// Grid line coordinate offset, in metres: at least 0 and less than `spacing_m`.
        line_offset_m: f32,
    },
    /// Cubic UV-edge glow with a partially white mixed edge line.
    EdgeGlow {
        /// Positive linear fade distance behind scene depth, in metres.
        fade_distance_m: f32,
        /// Multiplier for the edge glow, in the unit interval.
        glow_opacity: f32,
        /// Fractional UV thickness of the edge line, in the interval [0, 1).
        line_thickness: f32,
        /// Alpha used at the edge line, in the unit interval.
        line_opacity: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldProceduralDraw {
    /// Half-open range of vertex indices in the frame's vertex array.
    pub vertices: Range<u32>,
    /// Blending, depth and shader behavior for this draw.
    pub material: WorldProceduralMaterial,
    /// Triangle-list or line-list interpretation of the vertex range.
    pub topology: WorldProceduralTopology,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorldProceduralError {
    #[error("procedural geometry must contain complete nonempty triangles")]
    TriangleList,
    #[error("procedural geometry must contain complete nonempty line pairs")]
    LineList,
    #[error("procedural positions must be finite")]
    Position,
    #[error("procedural material parameters must be finite and in range")]
    MaterialParameter,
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
    /// Errors leave the frame unchanged. Draws do not write depth or cull faces.
    pub fn submit(
        &mut self,
        vertices: &[WorldProceduralVertex],
        material: WorldProceduralMaterial,
    ) -> Result<(), WorldProceduralError> {
        self.submit_topology(vertices, material, WorldProceduralTopology::TriangleList)
    }

    /// Appends complete line pairs with alpha blending and no depth writes.
    pub fn submit_lines(
        &mut self,
        vertices: &[WorldProceduralVertex],
        depth_tested: bool,
    ) -> Result<(), WorldProceduralError> {
        let material = if depth_tested {
            WorldProceduralMaterial::AlphaDepthTested
        } else {
            WorldProceduralMaterial::AlphaIgnoringDepth
        };
        self.submit_topology(vertices, material, WorldProceduralTopology::LineList)
    }

    fn submit_topology(
        &mut self,
        vertices: &[WorldProceduralVertex],
        material: WorldProceduralMaterial,
        topology: WorldProceduralTopology,
    ) -> Result<(), WorldProceduralError> {
        let divisor = match topology {
            WorldProceduralTopology::TriangleList => 3,
            WorldProceduralTopology::LineList => 2,
        };
        if vertices.is_empty() || !vertices.len().is_multiple_of(divisor) {
            return Err(match topology {
                WorldProceduralTopology::TriangleList => WorldProceduralError::TriangleList,
                WorldProceduralTopology::LineList => WorldProceduralError::LineList,
            });
        }
        if self.draws.len() == MAX_DRAWS || vertices.len() > MAX_VERTICES - self.vertices.len() {
            return Err(WorldProceduralError::Budget);
        }
        validate_material(material)?;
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
            topology,
        });
        Ok(())
    }
}

fn validate_material(material: WorldProceduralMaterial) -> Result<(), WorldProceduralError> {
    let valid_unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
    let valid_positive = |v: f32| v.is_finite() && v > 0.0;
    match material {
        WorldProceduralMaterial::AlphaSoftOcclusion { fade_distance_m }
            if !valid_positive(fade_distance_m) =>
        {
            Err(WorldProceduralError::FadeDistance)
        }
        WorldProceduralMaterial::CellGrid {
            fade_distance_m,
            glow_opacity,
            glow_falloff,
            glow_feather,
            line_thickness_m,
            spacing_m,
            line_offset_m,
        } => {
            if valid_positive(fade_distance_m)
                && valid_unit(glow_opacity)
                && valid_positive(glow_falloff)
                && valid_positive(glow_feather)
                && valid_positive(line_thickness_m)
                && valid_positive(spacing_m)
                && line_thickness_m < spacing_m
                && line_offset_m.is_finite()
                && line_offset_m >= 0.0
                && line_offset_m < spacing_m
            {
                Ok(())
            } else {
                Err(WorldProceduralError::MaterialParameter)
            }
        }
        WorldProceduralMaterial::EdgeGlow {
            fade_distance_m,
            glow_opacity,
            line_thickness,
            line_opacity,
        } => {
            if valid_positive(fade_distance_m)
                && valid_unit(glow_opacity)
                && line_thickness.is_finite()
                && (0.0..1.0).contains(&line_thickness)
                && valid_unit(line_opacity)
            {
                Ok(())
            } else {
                Err(WorldProceduralError::MaterialParameter)
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
