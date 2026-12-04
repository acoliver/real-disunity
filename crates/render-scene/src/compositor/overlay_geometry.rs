/// Creation-time geometry and modulation evidence from the exact uploaded overlay streams.
/// Vertex positions are projected from bytes 0..12 of each packed vertex, the attributes used
/// by `vs_ui_overlay` for screen position and depth. The other byte vectors are the exact
/// instance, tint and corner-color uploads bound by the observed draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayGeometryCreation {
    pub vertex_position_bytes: Vec<u8>,
    pub instance_bytes: Vec<u8>,
    pub tint_bytes: Vec<u8>,
    pub corner_color_bytes: Vec<u8>,
}

impl OverlayGeometryCreation {
    #[cfg(any(test, target_os = "linux"))]
    pub(crate) fn from_uploads(
        vertices: &[u8],
        instances: &[u8],
        tint: &[u8],
        corner_colors: &[u8],
    ) -> Self {
        let vertex_position_bytes = vertices
            .chunks_exact(crate::geometry::VERTEX_BYTES)
            .flat_map(|vertex| vertex[..12].iter().copied())
            .collect();
        Self {
            vertex_position_bytes,
            instance_bytes: instances.to_vec(),
            tint_bytes: tint.to_vec(),
            corner_color_bytes: corner_colors.to_vec(),
        }
    }
}
