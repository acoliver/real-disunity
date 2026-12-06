//! Overlay-only draw style uniform: the distance field of a text draw, and whether the texture
//! holds colour premultiplied by its alpha. Ordinary groups bind an explicit zero record.
use worldrunner_world_simulation::ui::presentation::UiDistanceStyle;

pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("UI distance style"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(48),
            },
            count: None,
        }],
    })
}

pub(super) fn pack(
    style: Option<UiDistanceStyle>,
    premultiplied: bool,
    desaturation: f32,
    gamma: f32,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(48);
    let (spread, radius, mode, color) = style.map_or((0., 0., 0, [0.; 4]), |s| {
        (s.spread_px, s.radius_px, s.mode as u32, s.effect_color)
    });
    bytes.extend(spread.to_le_bytes());
    bytes.extend(radius.to_le_bytes());
    bytes.extend(mode.to_le_bytes());
    bytes.extend(u32::from(premultiplied).to_le_bytes());
    bytes.extend(desaturation.to_le_bytes());
    bytes.extend(gamma.to_le_bytes());
    bytes.extend([0; 8]);
    bytes.extend(color.into_iter().flat_map(f32::to_le_bytes));
    bytes
}

pub(super) fn validate(quad: &super::DynamicQuad, index: usize) -> Result<(), super::DynamicError> {
    let Some(style) = quad.distance_field else {
        return Ok(());
    };
    let invalid = || super::DynamicError::InvalidQuad {
        index,
        field: "distance_field",
    };
    style.validate().map_err(|_| invalid())?;
    if !quad.overlay || quad.texture.is_none() || quad.triangle_uv.is_some() {
        return Err(invalid());
    }
    let corners = quad.corners.ok_or_else(invalid)?;
    worldrunner_world_simulation::ui::presentation::validate_distance_mapping(corners, quad.uv_rect)
        .map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_world_simulation::ui::presentation::UiDistanceMode;
    #[test]
    fn uniform_layout_and_ordinary_reset() {
        let ordinary = pack(None, false, 0., 1.);
        assert_eq!(ordinary.len(), 48);
        assert_eq!(&ordinary[20..24], &1_f32.to_le_bytes());
        assert!(
            ordinary[..20]
                .iter()
                .chain(&ordinary[24..])
                .all(|byte| *byte == 0)
        );
        assert_eq!(&pack(None, true, 0., 1.)[12..16], &1_u32.to_le_bytes());
        let bytes = pack(
            Some(UiDistanceStyle {
                spread_px: 8.,
                radius_px: 2.,
                mode: UiDistanceMode::Glow,
                effect_color: [0.25, 0.5, 0.75, 1.],
            }),
            false,
            0.25,
            1.7,
        );
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[0..4], &8_f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &2_f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &3_u32.to_le_bytes());
        assert_eq!(&bytes[12..16], &[0; 4]);
        assert_eq!(&bytes[16..20], &0.25_f32.to_le_bytes());
        assert_eq!(&bytes[20..24], &1.7_f32.to_le_bytes());
        assert_eq!(&bytes[32..36], &0.25_f32.to_le_bytes());
        assert_eq!(&bytes[44..48], &1_f32.to_le_bytes());
    }

    #[test]
    fn draw_evidence_bytes_match_uploaded_layout_and_effect_fields() {
        let bytes = pack(
            Some(UiDistanceStyle {
                spread_px: 6.,
                radius_px: 1.5,
                mode: UiDistanceMode::Glow,
                effect_color: [0.1, 0.2, 0.3, 0.4],
            }),
            true,
            1.,
            1.,
        );
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[16..20], &1_f32.to_le_bytes());
        assert_eq!(&bytes[20..24], &1_f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &3_u32.to_le_bytes());
        assert_eq!(&bytes[12..16], &1_u32.to_le_bytes());
    }
}
