//! The geometry layouts an object program is made for.
//!
//! A skinned level's vertices carry a skin word and its instances an entry in the auxiliary
//! skin stream, so it needs a vertex stage with those inputs, a vertex layout that declares
//! them and a material set that binds the scene palette. The static layout is every other
//! level, and its programs, layouts and sets are the ones that existed before skinning.

use std::sync::OnceLock;

use worldrunner_render_program::runtime::{VertexBufferSpec, VertexLayoutSpec};

use crate::geometry::{
    DRAW_INSTANCE_STRIDE, VERTEX_STRIDE, draw_instance_attributes, previous_instance_attributes,
    vertex_attributes,
};
use crate::skinning::{
    SKIN_INSTANCE_BYTES, SKINNED_VERTEX_BYTES, skin_instance_attributes, skinned_vertex_attributes,
};

/// Which vertex format a mesh level is uploaded in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum GeometryLayout {
    #[default]
    Static,
    Skinned,
}

impl GeometryLayout {
    /// The layout of a level that has influences (`skinned`) or has none.
    pub(crate) const fn of(skinned: bool) -> Self {
        if skinned { Self::Skinned } else { Self::Static }
    }

    pub(crate) const fn is_skinned(self) -> bool {
        matches!(self, Self::Skinned)
    }

    /// Bytes of one vertex of this format, which is the stride of the geometry stream.
    pub(crate) const fn vertex_stride(self) -> u64 {
        match self {
            Self::Static => VERTEX_STRIDE,
            Self::Skinned => SKINNED_VERTEX_BYTES as u64,
        }
    }

    /// The geometry stream, slot 0.
    fn vertex_buffer(self) -> VertexBufferSpec {
        let attributes = match self {
            Self::Static => vertex_attributes().to_vec(),
            Self::Skinned => skinned_vertex_attributes().to_vec(),
        };
        VertexBufferSpec {
            stride: self.vertex_stride(),
            step: wgpu::VertexStepMode::Vertex,
            attributes,
        }
    }
}

/// How the pipelines read the mesh, instance and, past those, either the previous-instance
/// buffer of the velocity contexts or the skin stream of a skinned layout.
///
/// A skinned layout has no previous-instance form yet: the velocity contexts refuse it before
/// they ask for a layout, so combining the two here is a programming error.
pub(crate) fn vertex_layout(
    previous_transforms: bool,
    geometry: GeometryLayout,
) -> &'static VertexLayoutSpec {
    static LAYOUTS: OnceLock<[VertexLayoutSpec; 3]> = OnceLock::new();
    assert!(
        !(previous_transforms && geometry.is_skinned()),
        "skinned geometry has no previous-pose vertex layout"
    );
    let layouts = LAYOUTS.get_or_init(|| {
        [
            build_layout(false, GeometryLayout::Static),
            build_layout(true, GeometryLayout::Static),
            build_layout(false, GeometryLayout::Skinned),
        ]
    });
    &layouts[match (previous_transforms, geometry) {
        (false, GeometryLayout::Static) => 0,
        (true, GeometryLayout::Static) => 1,
        (_, GeometryLayout::Skinned) => 2,
    }]
}

fn build_layout(previous_transforms: bool, geometry: GeometryLayout) -> VertexLayoutSpec {
    let mut buffers = vec![
        geometry.vertex_buffer(),
        VertexBufferSpec {
            stride: DRAW_INSTANCE_STRIDE,
            step: wgpu::VertexStepMode::Instance,
            attributes: draw_instance_attributes().to_vec(),
        },
    ];
    if previous_transforms {
        buffers.push(VertexBufferSpec {
            stride: DRAW_INSTANCE_STRIDE,
            step: wgpu::VertexStepMode::Instance,
            attributes: previous_instance_attributes().to_vec(),
        });
    } else if geometry.is_skinned() {
        buffers.push(VertexBufferSpec {
            stride: SKIN_INSTANCE_BYTES as u64,
            step: wgpu::VertexStepMode::Instance,
            attributes: skin_instance_attributes().to_vec(),
        });
    }
    VertexLayoutSpec::new(buffers)
}
