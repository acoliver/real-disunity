//! Retained, display-space object contours. IDs are loaded as integers at every sample.
mod gpu;
#[cfg(test)]
mod gpu_tests;
pub mod reference;

use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_plan::{SceneContourBlend, SceneContourStyle, SceneContours};

/// One admitted slot's immutable mask/style bindings and encoder-ordered frame parameters.
#[derive(Clone, Debug)]
pub struct ContourComposite {
    ids: wgpu::Texture,
    table: SceneContours,
    styles: Tracked<wgpu::Buffer>,
    frame: Tracked<wgpu::Buffer>,
}

impl ContourComposite {
    /// Supply a sampleable, single-level `R8Uint` D2 image, with the scene depth's sample count.
    pub fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        ids: &wgpu::Texture,
        table: &SceneContours,
    ) -> Result<Self, crate::PostError> {
        table
            .validate()
            .map_err(|_| crate::PostError::UnsupportedProfile("contour styles"))?;
        if ids.format() != wgpu::TextureFormat::R8Uint
            || ids.dimension() != wgpu::TextureDimension::D2
            || ids.depth_or_array_layers() != 1
            || ids.mip_level_count() != 1
            || !ids.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
            || !matches!(ids.sample_count(), 1 | 2 | 4 | 8)
        {
            return Err(crate::PostError::UnsupportedProfile("contour ID texture"));
        }
        let bytes: Vec<_> = table
            .styles()
            .iter()
            .flat_map(|style| style_bytes(style.as_ref()))
            .collect();
        let styles = census.create_buffer_init(
            device,
            "contour style table",
            ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("contour style table"),
                contents: &bytes,
                usage: wgpu::BufferUsages::STORAGE,
            },
        )?;
        let frame = census.create_buffer(
            device,
            "contour frame clock and grid mapping",
            ResourceClass::Uniform,
            &wgpu::BufferDescriptor {
                label: Some("contour frame clock and grid mapping"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )?;
        Ok(Self {
            ids: ids.clone(),
            table: table.clone(),
            styles,
            frame,
        })
    }

    pub(crate) fn matches(&self, ids: &wgpu::Texture, table: &SceneContours) -> bool {
        self.ids == *ids && self.table == *table
    }

    /// Jitter is render-pixel displacement (+y down) from the unjittered post grid.
    /// Pass zero when scene colour remains on its jittered grid. Time is the animation clock.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        time_ms: u32,
        jitter_pixels: [f32; 2],
    ) -> Result<(), crate::PostError> {
        if jitter_pixels.iter().any(|v| !v.is_finite()) {
            return Err(crate::PostError::UnsupportedProfile(
                "contour jitter must be finite",
            ));
        }
        let bytes: Vec<_> = [
            jitter_pixels[0].to_bits(),
            jitter_pixels[1].to_bits(),
            0,
            0,
            time_ms,
            0,
            0,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        let publications =
            worldrunner_render_gpu::submission::Publications::for_encoder(encoder)
                .map_err(|error| crate::PostError::Frame(crate::FrameError::Transaction(error)))?;
        let staging = publications.authority().census().create_buffer_init(
            device,
            "immutable contour frame",
            ResourceClass::Staging,
            &wgpu::util::BufferInitDescriptor {
                label: Some("immutable contour frame"),
                contents: &bytes,
                usage: wgpu::BufferUsages::COPY_SRC,
            },
        )?;
        let owner = worldrunner_render_gpu::submission::FrameOwner::new(
            staging.clone(),
            publications.authority(),
        );
        worldrunner_render_gpu::submission::Publications::retain_lease(encoder, &owner.lease())
            .map_err(|error| match error {
                worldrunner_render_gpu::submission::SubmitError::Transaction(error) => {
                    crate::PostError::Frame(crate::FrameError::Transaction(error))
                }
                _ => crate::PostError::Frame(crate::FrameError::FeaturePreparation {
                    feature: "contour composite",
                    reason: error.to_string(),
                }),
            })?;
        encoder.copy_buffer_to_buffer(&staging, 0, &self.frame, 0, 32);
        owner.detach();
        Ok(())
    }

    /// Append after tonemap/grading and before display AA, sharpening and upscaling.
    /// Input/output are display-linear. Blending converts RGB to display sRGB and back;
    /// style RGB is authored in display sRGB. Scene alpha passes through unchanged.
    pub fn append(
        &self,
        device: &wgpu::Device,
        set: &mut crate::StageSet,
        source: &wgpu::TextureView,
        output: (wgpu::TextureFormat, crate::StageTarget),
    ) -> Result<(), crate::PostError> {
        gpu::append(self, device, set, source, output)
    }
}

fn ratio(value: u32) -> f32 {
    let [b0, b1, b2, b3] = value.to_le_bytes();
    (f32::from(u16::from_le_bytes([b2, b3])) * 65_536.0 + f32::from(u16::from_le_bytes([b0, b1])))
        / 1_000_000.0
}

fn style_bytes(style: Option<&SceneContourStyle>) -> Vec<u8> {
    let Some(style) = style else {
        return vec![0; 96];
    };
    let fill = style.fill.unwrap_or_default();
    let floats = style
        .color_micro
        .into_iter()
        .chain(fill.filler_color_micro)
        .chain(fill.edge_color_micro)
        .chain([
            style.size_micro,
            fill.inner_width_micro,
            fill.aberration_shift_micro,
            fill.effect_strength_micro,
        ])
        .chain([
            fill.grain_strength_micro,
            fill.aberration_strength_micro,
            fill.interlacing_strength_micro,
            u32::from(style.fill.is_some()) * 1_000_000,
        ]);
    floats
        .flat_map(|v| ratio(v).to_le_bytes())
        .chain(
            [
                style.pulse_period_milliseconds,
                style.pulse_power_micro,
                u32::from(style.blend == SceneContourBlend::Additive),
                1,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes),
        )
        .collect()
}
