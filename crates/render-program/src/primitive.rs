//! How a pipeline joins its vertices into primitives.

use crate::error::ProgramError;
use crate::packet::TargetSignature;
use crate::state::{RasterState, RenderState};

/// The topology of a pipeline and, for a strip read through indices, the index format whose
/// largest value restarts the strip.
///
/// wgpu refuses an indexed draw of a strip whose pipeline does not name the index buffer's
/// format, and refuses a pipeline that names a format for a list. So the format is kept for
/// strips only, and two list pipelines that differ only in the index format of their draws are
/// one pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Primitive {
    topology: wgpu::PrimitiveTopology,
    strip_index_format: Option<wgpu::IndexFormat>,
}

impl Primitive {
    /// Separate triangles, the topology of meshes and fullscreen draws.
    pub(crate) const TRIANGLE_LIST: Self = Self {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
    };

    /// `topology` over vertices read through indices of `index`, or in order when it is `None`.
    pub(crate) fn new(topology: wgpu::PrimitiveTopology, index: Option<wgpu::IndexFormat>) -> Self {
        Self {
            topology,
            strip_index_format: index.filter(|_| topology.is_strip()),
        }
    }

    pub(crate) fn state(self, raster: &RasterState) -> wgpu::PrimitiveState {
        wgpu::PrimitiveState {
            topology: self.topology,
            strip_index_format: self.strip_index_format,
            front_face: raster.front_face,
            cull_mode: raster.cull,
            ..wgpu::PrimitiveState::default()
        }
    }

    /// Refuses a depth bias for points and lines, which wgpu applies to triangles only and
    /// refuses when the pipeline is created. Without a depth attachment the bias is not drawn.
    pub(crate) fn check(
        self,
        state: &RenderState,
        signature: TargetSignature,
    ) -> Result<(), ProgramError> {
        let biased = state
            .depth
            .is_some_and(|depth| depth.bias.is_enabled() || depth.bias.clamp != 0.0);
        if biased && signature.depth().is_some() && !self.topology.is_triangles() {
            return Err(ProgramError::DepthBiasWithoutTriangles {
                topology: self.topology,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wgpu::{IndexFormat, PrimitiveTopology};

    use super::Primitive;

    #[test]
    fn primitives_that_differ_in_topology_or_strip_index_format_differ() {
        let strip = |index| Primitive::new(PrimitiveTopology::TriangleStrip, index);
        assert_ne!(Primitive::TRIANGLE_LIST, strip(None));
        assert_ne!(
            strip(Some(IndexFormat::Uint16)),
            strip(Some(IndexFormat::Uint32))
        );
        assert_ne!(strip(None), strip(Some(IndexFormat::Uint16)));
    }
}
