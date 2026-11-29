/// Attachment and output policy: an `Rgba16Float` scene of `samples` per pixel, shown through
/// `tone_map`. Scene anti-aliasing effects remain independent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameProfile {
    Hdr {
        samples: u32,
        tone_map: worldrunner_render_post::ToneMap,
    },
    HdrNativeRcas {
        samples: u32,
        tone_map: worldrunner_render_post::ToneMap,
        rcas: worldrunner_render_post::NativeRcasSettings,
    },
    HdrUpscaled {
        samples: u32,
        tone_map: worldrunner_render_post::ToneMap,
        scale: worldrunner_render_plan::post::RenderScale,
        upscale: worldrunner_render_plan::post::UpscaleSettings,
    },
}
impl FrameProfile {
    pub const fn target(self) -> (wgpu::TextureFormat, u32) {
        match self {
            Self::Hdr { samples, .. }
            | Self::HdrNativeRcas { samples, .. }
            | Self::HdrUpscaled { samples, .. } => (wgpu::TextureFormat::Rgba16Float, samples),
        }
    }
}
