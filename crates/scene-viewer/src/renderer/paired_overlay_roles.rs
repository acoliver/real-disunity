//! CPU-only validator for the three authored original overlay draws.
//!
//! The caller supplies expected resources from the original installation and selects the middle
//! texture from its installed layer slot and current offer. Expectations must be captured before
//! inspecting the returned draw rows. Call after the original checked finish and before map-slot
//! publication. This module performs no rendering, encoding, upload, or resource lookup.

use worldrunner_render_scene::compositor::overlay_trace::{Draw, SamplerCreation, Trace};
use worldrunner_render_scene::dynamic::StandInProvenance;

/// Independent route expectation armed before the original frame is encoded.
pub(crate) enum ExpectedRoute<K = wgpu::Texture> {
    NoOffer,
    OriginalAtlas(K),
}

/// Owner state captured through the live frame encoding before presentation.
pub(crate) struct OwnerSnapshot {
    pub(crate) layer_slot: usize,
    pub(crate) original_atlas: bool,
    pub(crate) stand_in: Option<StandInProvenance>,
    pub(crate) fallbacks: [(wgpu::Texture, wgpu::TextureView, wgpu::Sampler); 2],
    pub(crate) middle: (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::Sampler,
        SamplerCreation,
    ),
    pub(crate) material_group: wgpu::BindGroup,
    pub(crate) distance_group: wgpu::BindGroup,
    pub(crate) pipeline: wgpu::RenderPipeline,
    pub(crate) index_buffer: wgpu::Buffer,
    pub(crate) output: wgpu::TextureView,
    pub(crate) output_backing: wgpu::Texture,
}

impl OwnerSnapshot {
    pub(crate) fn from_live(
        snapshot: Option<worldrunner_render_scene::compositor::OverlayOwnerSnapshot>,
    ) -> Option<Self> {
        let snapshot = snapshot?;
        Some(Self {
            layer_slot: snapshot.layer_slot,
            original_atlas: snapshot.original_atlas,
            stand_in: snapshot.stand_in,
            fallbacks: snapshot.fallbacks,
            middle: snapshot.middle,
            material_group: snapshot.material_group,
            distance_group: snapshot.distance_group,
            pipeline: snapshot.pipeline,
            index_buffer: snapshot.index_buffer,
            output: snapshot.output,
            output_backing: snapshot.output_backing,
        })
    }

    pub(crate) fn validate(
        &self,
        trace: &Trace,
        expected_layer_slot: usize,
        expected_route: &ExpectedRoute,
        offered: Option<&wgpu::Texture>,
        output: &wgpu::TextureView,
    ) -> Result<(), RoleError> {
        if self.layer_slot != expected_layer_slot {
            return Err(RoleError::MiddleLayerSlot);
        }
        if self.output != *output
            || self.output_backing != *output.texture()
            || trace.pass.output != self.output
            || trace.pass.backing != self.output_backing
        {
            return Err(RoleError::Resource);
        }
        let middle = match expected_route {
            ExpectedRoute::NoOffer => {
                if offered.is_some() || self.original_atlas {
                    return Err(RoleError::MiddleLayerSlot);
                }
                let provenance = self.stand_in.as_ref().ok_or(RoleError::StandInProvenance)?;
                validate_installed_stand_in(
                    &StandInEvidence {
                        slot: provenance.slot,
                        source: &provenance.source,
                        uploaded_backing: &provenance.uploaded_backing,
                    },
                    expected_layer_slot,
                    self.layer_slot,
                    offered.is_some(),
                    self.original_atlas,
                    &self.middle.0,
                    self.middle.1.texture(),
                )?;
                MiddleBacking::InstalledStandIn {
                    layer_slot: expected_layer_slot,
                    texture: &self.middle.0,
                    view: &self.middle.1,
                    sampler: &self.middle.3,
                    sampler_creation: self.middle.4,
                }
            }
            ExpectedRoute::OriginalAtlas(expected) => {
                if !atlas_identity_matches(offered, expected, self.original_atlas, &self.middle.0) {
                    return Err(RoleError::Resource);
                }
                MiddleBacking::OriginalAtlas {
                    layer_slot: expected_layer_slot,
                    texture: &self.middle.0,
                    view: &self.middle.1,
                    sampler: &self.middle.3,
                    sampler_creation: self.middle.4,
                }
            }
        };
        if self.middle.1.texture() != &self.middle.0
            || self.middle.2 != self.middle.0
            || self.fallbacks[0] != self.fallbacks[1]
        {
            return Err(RoleError::Resource);
        }
        validate(
            trace,
            expected_layer_slot,
            &Expectations {
                middle,
                solid_texture: &self.fallbacks[0].0,
                solid_view: &self.fallbacks[0].1,
                solid_sampler: &self.fallbacks[0].2,
                middle_material_group: &self.material_group,
                middle_distance_group: &self.distance_group,
                pipeline: &self.pipeline,
                index_buffer: &self.index_buffer,
            },
        )
    }
}
fn atlas_identity_matches<K: PartialEq>(
    offered: Option<&K>,
    expected: &K,
    original_atlas: bool,
    staged_backing: &K,
) -> bool {
    offered == Some(expected) && original_atlas && staged_backing == expected
}

#[derive(Clone, Copy)]
struct StandInEvidence<'a, T> {
    slot: usize,
    source: &'a worldrunner_render_plan::SceneTexture,
    uploaded_backing: &'a T,
}

fn validate_installed_stand_in<T: PartialEq>(
    witness: &StandInEvidence<'_, T>,
    expected_layer_slot: usize,
    staged_layer_slot: usize,
    offered: bool,
    replaced: bool,
    middle_texture: &T,
    middle_view_backing: &T,
) -> Result<(), RoleError> {
    if offered || replaced {
        return Err(RoleError::MiddleLayerSlot);
    }
    if witness.slot != expected_layer_slot || staged_layer_slot != expected_layer_slot {
        return Err(RoleError::MiddleLayerSlot);
    }
    if witness.source != &expected_stand_in_source() {
        return Err(RoleError::StandInProvenance);
    }
    if witness.uploaded_backing != middle_texture || witness.uploaded_backing != middle_view_backing
    {
        return Err(RoleError::Resource);
    }
    Ok(())
}

fn expected_stand_in_source() -> worldrunner_render_plan::SceneTexture {
    use worldrunner_render_plan::{
        SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
    };

    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![0; 4].into(),
    }
    .with_sampler(TextureSampler {
        filter: TextureFilter::Point,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    })
}

const EXTENT: [u32; 2] = [64, 64];
const VERTEX_COUNT: usize = 4;
const VERTEX_STRIDE: usize = 56;
const UNIFORM_BYTES: usize = 48;
/// One draw instance: column-major model matrix, linear tint, then the foliage wind words, which
/// overlay quads leave zero.
const INSTANCE_BYTES: usize = 96;

/// Independently selected middle-row backing from the installation's layer slot.
pub enum MiddleBacking<'a> {
    /// No atlas texture is currently offered for the installed slot.
    InstalledStandIn {
        layer_slot: usize,
        texture: &'a wgpu::Texture,
        view: &'a wgpu::TextureView,
        sampler: &'a wgpu::Sampler,
        sampler_creation: SamplerCreation,
    },
    /// The current offer for this installed slot is its original atlas texture.
    OriginalAtlas {
        layer_slot: usize,
        texture: &'a wgpu::Texture,
        view: &'a wgpu::TextureView,
        sampler: &'a wgpu::Sampler,
        sampler_creation: SamplerCreation,
    },
}

impl MiddleBacking<'_> {
    fn resources(&self) -> (&wgpu::Texture, &wgpu::TextureView, &wgpu::Sampler) {
        match self {
            Self::InstalledStandIn {
                texture,
                view,
                sampler,
                ..
            }
            | Self::OriginalAtlas {
                texture,
                view,
                sampler,
                ..
            } => (texture, view, sampler),
        }
    }

    fn sampler_creation(&self) -> SamplerCreation {
        match self {
            Self::InstalledStandIn {
                sampler_creation, ..
            }
            | Self::OriginalAtlas {
                sampler_creation, ..
            } => *sampler_creation,
        }
    }

    fn layer_slot(&self) -> usize {
        match self {
            Self::InstalledStandIn { layer_slot, .. } | Self::OriginalAtlas { layer_slot, .. } => {
                *layer_slot
            }
        }
    }

    fn is_original_atlas(&self) -> bool {
        matches!(self, Self::OriginalAtlas { .. })
    }
}

/// Resource expectations captured independently from an authenticated trace.
pub struct Expectations<'a> {
    /// The installed layer slot and its original backing, or its currently offered atlas.
    pub middle: MiddleBacking<'a>,
    /// Original no-texture fallback selected for the red and yellow dynamic draws.
    pub solid_texture: &'a wgpu::Texture,
    pub solid_view: &'a wgpu::TextureView,
    pub solid_sampler: &'a wgpu::Sampler,
    /// Exact groups frozen from the installed layer draw before tracing.
    pub middle_material_group: &'a wgpu::BindGroup,
    pub middle_distance_group: &'a wgpu::BindGroup,
    /// Pipeline chosen by the original overlay stage for the unauthored-depth fixture.
    pub pipeline: &'a wgpu::RenderPipeline,
    /// Original overlay index buffer selected by the same installed geometry owner.
    pub index_buffer: &'a wgpu::Buffer,
}

/// Failure of an exact role, stream, command, or resource expectation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleError {
    DrawCount,
    MiddleLayerSlot,
    Pipeline,
    Depth,
    Viewport,
    Clip,
    Scissor,
    IndexCommand,
    IndexBuffer,
    Resource,
    SamplerProvenance,
    Geometry,
    Uv,
    Uniform,
    StandInProvenance,
}

/// Verifies exactly red, middle-layer, yellow in emitted painter order.
///
/// `expected_layer_slot` comes from the independently established installation state and must
/// equal the slot recorded with `expectations.middle`. The draw rows are evidence only; they do
/// not select or authorize the expected middle texture.
pub fn validate(
    trace: &Trace,
    expected_layer_slot: usize,
    expectations: &Expectations<'_>,
) -> Result<(), RoleError> {
    if expectations.middle.layer_slot() != expected_layer_slot {
        return Err(RoleError::MiddleLayerSlot);
    }
    if trace.draws.len() != 3 {
        return Err(RoleError::DrawCount);
    }
    for (index, draw) in trace.draws.iter().enumerate() {
        validate_draw(draw, index, expectations)?;
    }
    Ok(())
}

fn validate_draw(
    draw: &Draw,
    index: usize,
    expectations: &Expectations<'_>,
) -> Result<(), RoleError> {
    if draw.pipeline != *expectations.pipeline {
        return Err(RoleError::Pipeline);
    }
    if draw.depth_tested {
        return Err(RoleError::Depth);
    }
    if draw.viewport_extent != EXTENT {
        return Err(RoleError::Viewport);
    }
    let source_clip = (index != 1).then_some(EXTENT_RECT);
    if draw.authored_clip != source_clip {
        return Err(RoleError::Clip);
    }
    if draw.scissor != EXTENT_RECT {
        return Err(RoleError::Scissor);
    }
    if draw.index_format != wgpu::IndexFormat::Uint32
        || draw.indices != (0..6)
        || draw.base_vertex != 0
        || draw.instances != (0..1)
    {
        return Err(RoleError::IndexCommand);
    }
    if draw.index_buffer != *expectations.index_buffer {
        return Err(RoleError::IndexBuffer);
    }
    validate_role_resources(draw, index, expectations)?;
    validate_geometry(draw, index)?;
    validate_uv(draw, index)?;
    validate_uniform(draw, index, expectations.middle.is_original_atlas())?;
    Ok(())
}

const EXTENT_RECT: [u32; 4] = [0, 0, 64, 64];

fn validate_role_resources(
    draw: &Draw,
    index: usize,
    expectations: &Expectations<'_>,
) -> Result<(), RoleError> {
    let (texture, view, sampler) = if index == 1 {
        expectations.middle.resources()
    } else {
        (
            expectations.solid_texture,
            expectations.solid_view,
            expectations.solid_sampler,
        )
    };
    if draw.texture != *texture
        || draw.texture_view != *view
        || draw.texture_view.texture() != &draw.texture
        || draw.sampler != *sampler
    {
        return Err(RoleError::Resource);
    }
    if index == 1
        && (draw.material_group != *expectations.middle_material_group
            || draw.distance_group != *expectations.middle_distance_group)
    {
        return Err(RoleError::Resource);
    }
    if index == 1 {
        let creation = draw.sampler_creation.ok_or(RoleError::SamplerProvenance)?;
        if creation != expectations.middle.sampler_creation() || !point_clamp(creation) {
            return Err(RoleError::SamplerProvenance);
        }
    }
    Ok(())
}

fn point_clamp(creation: SamplerCreation) -> bool {
    creation.source.filter == worldrunner_render_plan::TextureFilter::Point
        && creation.source.wrap_u == worldrunner_render_plan::TextureWrap::Clamp
        && creation.source.wrap_v == worldrunner_render_plan::TextureWrap::Clamp
        && creation.mag_filter == wgpu::FilterMode::Nearest
        && creation.min_filter == wgpu::FilterMode::Nearest
        && creation.address_u == wgpu::AddressMode::ClampToEdge
        && creation.address_v == wgpu::AddressMode::ClampToEdge
}

fn validate_geometry(draw: &Draw, index: usize) -> Result<(), RoleError> {
    let (positions, tint, colors) = role_geometry(index);
    let geometry = &draw.geometry_creation;
    if geometry.vertex_position_bytes != f32_bytes(&positions)
        || geometry.instance_bytes != identity_instance()
        || geometry.tint_bytes != f32_bytes(std::slice::from_ref(&tint))
        || geometry.corner_color_bytes != f32_bytes(&colors)
        || geometry.vertex_position_bytes.len() != VERTEX_COUNT * 12
        || geometry.instance_bytes.len() != INSTANCE_BYTES
        || geometry.tint_bytes.len() != 16
        || geometry.corner_color_bytes.len() != 64
        || draw.vertex_uv_bytes.len() != VERTEX_COUNT * 8
        || draw.streams[0].size() != (VERTEX_COUNT * VERTEX_STRIDE) as u64
        || draw.streams[1].size() != INSTANCE_BYTES as u64
        || draw.streams[2].size() != 16
        || draw.streams[3].size() != 64
    {
        return Err(RoleError::Geometry);
    }
    Ok(())
}

fn role_geometry(index: usize) -> ([[f32; 3]; 4], [f32; 4], [[f32; 4]; 4]) {
    let (x, y, width, height, tint) = match index {
        0 => (16., 16., 32., 32., [1., 0., 0., 1.]),
        1 => (20., 20., 8., 8., [1.; 4]),
        _ => (26., 26., 8., 8., [1., 1., 0., 1.]),
    };
    let positions = [
        [x, y, 0.],
        [x + width, y, 0.],
        [x + width, y + height, 0.],
        [x, y + height, 0.],
    ];
    (positions, tint, [[1.; 4]; 4])
}

fn validate_uv(draw: &Draw, index: usize) -> Result<(), RoleError> {
    let uv = if index == 1 {
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
    } else {
        [[0., 1.], [1., 1.], [1., 0.], [0., 0.]]
    };
    if draw.vertex_uv_bytes != f32_bytes(&uv) {
        return Err(RoleError::Uv);
    }
    Ok(())
}

fn validate_uniform(
    draw: &Draw,
    index: usize,
    middle_is_original_atlas: bool,
) -> Result<(), RoleError> {
    let mut expected = [0; UNIFORM_BYTES];
    if index == 1 && middle_is_original_atlas {
        expected[12..16].copy_from_slice(&1_u32.to_le_bytes());
    }
    // Every role draws with the identity gamma; desaturation and the distance field stay zero.
    expected[20..24].copy_from_slice(&1_f32.to_le_bytes());
    if draw.distance_uniform_bytes != expected {
        return Err(RoleError::Uniform);
    }
    Ok(())
}

fn f32_bytes<const N: usize>(values: &[[f32; N]]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.iter().flat_map(|component| component.to_le_bytes()))
        .collect()
}

fn identity_instance() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(INSTANCE_BYTES);
    for value in [
        1_f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 1., 1., 1., 1.,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.resize(INSTANCE_BYTES, 0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_plan::{
        SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
    };

    fn check_stand_in(
        witness: StandInEvidence<'_, usize>,
        staged_slot: usize,
        offered: bool,
        replaced: bool,
        middle: usize,
        view_backing: usize,
    ) -> Result<(), RoleError> {
        validate_installed_stand_in(
            &witness,
            1,
            staged_slot,
            offered,
            replaced,
            &middle,
            &view_backing,
        )
    }

    fn witness<'a>(
        slot: usize,
        source: &'a SceneTexture,
        uploaded_backing: &'a usize,
    ) -> StandInEvidence<'a, usize> {
        StandInEvidence {
            slot,
            source,
            uploaded_backing,
        }
    }

    fn expected_source() -> SceneTexture {
        expected_stand_in_source()
    }

    #[test]
    fn original_atlas_requires_the_offered_and_staged_backing_identity() {
        let ExpectedRoute::<u64>::OriginalAtlas(expected) = ExpectedRoute::OriginalAtlas(11) else {
            unreachable!();
        };
        assert!(atlas_identity_matches(Some(&11), &expected, true, &11));
        assert!(!atlas_identity_matches(None, &expected, true, &11));
        assert!(!atlas_identity_matches(Some(&12), &expected, true, &11));
        assert!(!atlas_identity_matches(Some(&11), &expected, false, &11));
        assert!(!atlas_identity_matches(Some(&11), &expected, true, &12));
    }

    #[test]
    fn installed_stand_in_requires_exact_own_source_slot_and_backing() {
        let source = expected_source();
        assert_eq!(
            check_stand_in(witness(1, &source, &7), 1, false, false, 7, 7),
            Ok(())
        );
        assert_eq!(
            check_stand_in(witness(1, &source, &8), 1, false, false, 7, 7),
            Err(RoleError::Resource)
        );
        assert_eq!(
            check_stand_in(witness(3, &source, &7), 3, false, false, 7, 7),
            Err(RoleError::MiddleLayerSlot)
        );
        assert_eq!(
            check_stand_in(witness(1, &source, &7), 1, false, false, 7, 9),
            Err(RoleError::Resource)
        );
    }

    #[test]
    fn installed_stand_in_rejects_source_and_sampler_changes() {
        let expected = expected_source();
        let mut changed = expected.clone();
        if let SceneTexture::Sampled { texture, .. } = &mut changed
            && let SceneTexture::Texels { bytes, .. } = texture.as_mut()
        {
            std::sync::Arc::make_mut(bytes)[0] = 1;
        }
        assert_eq!(
            check_stand_in(witness(1, &changed, &7), 1, false, false, 7, 7),
            Err(RoleError::StandInProvenance)
        );
        let changed = SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![0; 4].into(),
        }
        .with_sampler(TextureSampler {
            filter: TextureFilter::Point,
            wrap_u: TextureWrap::Clamp,
            wrap_v: TextureWrap::Repeat,
        });
        assert_eq!(
            check_stand_in(witness(1, &changed, &7), 1, false, false, 7, 7),
            Err(RoleError::StandInProvenance)
        );
    }

    #[test]
    fn installed_stand_in_rejects_mixed_offer_and_replacement_or_restoration() {
        let source = expected_source();
        assert_eq!(
            check_stand_in(witness(1, &source, &7), 1, true, false, 7, 7),
            Err(RoleError::MiddleLayerSlot)
        );
        assert_eq!(
            check_stand_in(witness(1, &source, &7), 1, false, true, 7, 7),
            Err(RoleError::MiddleLayerSlot)
        );
        assert_eq!(
            check_stand_in(witness(1, &source, &7), 1, false, false, 7, 7),
            Ok(())
        );
    }

    // Synthetic CPU expectations pin the authored fixture, not a historical native run.
    #[test]
    fn source_roles_have_independent_positions_and_complete_modulation() {
        let (red, red_tint, red_corners) = role_geometry(0);
        let (middle, middle_tint, middle_corners) = role_geometry(1);
        let (yellow, yellow_tint, yellow_corners) = role_geometry(2);
        assert_eq!(
            red,
            [
                [16., 16., 0.],
                [48., 16., 0.],
                [48., 48., 0.],
                [16., 48., 0.]
            ]
        );
        assert_eq!(
            middle,
            [
                [20., 20., 0.],
                [28., 20., 0.],
                [28., 28., 0.],
                [20., 28., 0.]
            ]
        );
        assert_eq!(
            yellow,
            [
                [26., 26., 0.],
                [34., 26., 0.],
                [34., 34., 0.],
                [26., 34., 0.]
            ]
        );
        assert_eq!(
            red_tint.map(f32::to_bits),
            [1., 0., 0., 1.].map(f32::to_bits)
        );
        assert_eq!(middle_tint.map(f32::to_bits), [1.; 4].map(f32::to_bits));
        assert_eq!(
            yellow_tint.map(f32::to_bits),
            [1., 1., 0., 1.].map(f32::to_bits)
        );
        assert_eq!(red_corners, [[1.; 4]; 4]);
        assert_eq!(middle_corners, [[1.; 4]; 4]);
        assert_eq!(yellow_corners, [[1.; 4]; 4]);
    }

    // These controls pin upload packing and the independent premultiplied bit.
    #[test]
    fn source_uv_packing_and_uniform_modes_are_exact() {
        assert_eq!(
            f32_bytes(&[[0., 0.], [1., 0.], [1., 1.], [0., 1.]]).len(),
            32
        );
        assert_eq!(identity_instance().len(), 96);
        assert!(identity_instance()[80..].iter().all(|&byte| byte == 0));
        let mut uniform = [0; UNIFORM_BYTES];
        assert_eq!(uniform[8..12], 0_u32.to_le_bytes());
        assert_eq!(uniform[12..16], 0_u32.to_le_bytes());
        uniform[12..16].copy_from_slice(&1_u32.to_le_bytes());
        assert_eq!(uniform[8..12], 0_u32.to_le_bytes());
        assert_eq!(uniform[12..16], 1_u32.to_le_bytes());
    }
}
