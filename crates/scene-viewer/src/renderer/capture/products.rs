#[cfg(all(test, feature = "test-support", target_os = "linux"))]
mod pre_take;
use super::super::readback::Capture;
use crate::{CaptureOutput, RetainedCaptureProducts, ViewerError};
use worldrunner_render_gpu::submission::Submitted;
use worldrunner_render_post::{FrameConfig, Readback, contracts::AsyncReadback};
use worldrunner_render_scene::{
    Viewport,
    compositor::{ConfiguredFrameRenderer, FeatureCapture, FeatureTarget},
    device::GpuContext,
    offscreen::{LinearRgbaImage, Rgba16FloatImage, ScalarImage},
};

pub(in crate::renderer) struct Products {
    scene: Option<SceneSource>,
    pub display: Option<Capture>,
    native: Vec<Native>,
    terms: Vec<worldrunner_render_scene::compositor::terms::TermCapture>,
    completed: RetainedCaptureProducts,
}
struct SceneSource {
    generation: u64,
    fitted_submission: Option<Submitted>,
}
struct Native {
    output: CaptureOutput,
    texture: wgpu::Texture,
    readback: Readback,
    size: [u32; 2],
    lanes: u32,
    columns: u32,
    stride: [u32; 2],
    layer: u32,
    mapping: Option<AsyncReadback>,
    done: bool,
}
impl Native {
    fn new(
        context: &GpuContext,
        target: FeatureCapture<'_>,
        output: CaptureOutput,
    ) -> Result<Self, ViewerError> {
        Ok(Self {
            output,
            texture: target.texture.clone(),
            size: target.size,
            lanes: target.lanes,
            columns: target.columns,
            stride: target.stride,
            layer: target.layer,
            readback: Readback::new(
                context.device(),
                context.submission().census(),
                FrameConfig::new(target.size, target.texture.format(), 1),
                crate::renderer::CAPTURE_READBACK_REQUEST_BYTES,
            )?,
            mapping: None,
            done: false,
        })
    }
    fn collect(&mut self, products: &mut RetainedCaptureProducts) -> Result<bool, ViewerError> {
        if self.done {
            return Ok(true);
        }
        let mapping = self
            .mapping
            .as_mut()
            .ok_or_else(|| ViewerError::Driver("capture readback was not submitted".into()))?;
        let Some(bytes) = self.readback.try_read_async(mapping)? else {
            return Ok(false);
        };
        self.mapping = None;
        let viewport = Viewport {
            width: self.size[0],
            height: self.size[1],
        };
        let format = self.texture.format();
        match self.output {
            CaptureOutput::Specular => {
                products.specular = Some(Rgba16FloatImage { viewport, bytes });
            }
            CaptureOutput::LinearHdr
            | CaptureOutput::Normals
            | CaptureOutput::Albedo
            | CaptureOutput::SunVisibility
            | CaptureOutput::DirectDiffuse
            | CaptureOutput::AmbientDiffuse
            | CaptureOutput::EnvironmentSpecular
            | CaptureOutput::SunSpecular => {
                let image = LinearRgbaImage::from_native(viewport, format, &bytes)
                    .map_err(|e| ViewerError::Gpu(e.to_string()))?;
                match self.output {
                    CaptureOutput::LinearHdr => products.linear_hdr = Some(image),
                    CaptureOutput::Normals => products.normals = Some(image),
                    output if output.term().is_some() => {
                        products.store_term(self.output, image);
                    }
                    _ => unreachable!("colour output"),
                }
            }
            output => {
                let image = ScalarImage::from_native(viewport, format, &bytes)
                    .map_err(|e| ViewerError::Gpu(e.to_string()))?;
                match output {
                    CaptureOutput::Depth => products.depth = Some(image),
                    CaptureOutput::AmbientOcclusion => products.ambient_occlusion = Some(image),
                    CaptureOutput::SsrConfidence => {
                        products.ssr_confidence = Some(image);
                    }
                    CaptureOutput::SsrConfidenceWater => {
                        products.ssr_confidence_water = Some(image);
                    }
                    _ => unreachable!("native feature"),
                }
            }
        }
        self.done = true;
        Ok(true)
    }
}
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(in crate::renderer) struct DisplayRoute {
    pub extent: Viewport,
    pub format: wgpu::TextureFormat,
}

/// The texture an ordinary frame rendered its display into.
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(in crate::renderer) struct OrdinaryBacking<'a> {
    pub texture: &'a wgpu::Texture,
    pub render_extent: Viewport,
    pub owned_by_execution: bool,
    pub presents: bool,
}

/// Outputs read from frame attachments that the stock scene's encoding writes.
const STOCK_ATTACHMENTS: [(CaptureOutput, FeatureTarget); 6] = [
    (CaptureOutput::Specular, FeatureTarget::Specular),
    (CaptureOutput::Depth, FeatureTarget::Depth),
    (CaptureOutput::Normals, FeatureTarget::Normals),
    (
        CaptureOutput::AmbientOcclusion,
        FeatureTarget::AmbientOcclusion,
    ),
    (CaptureOutput::SsrConfidence, FeatureTarget::SsrConfidence),
    (
        CaptureOutput::SsrConfidenceWater,
        FeatureTarget::SsrConfidenceWater,
    ),
];

impl Products {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(in crate::renderer) fn pre_take_display(
        &self,
        backing: OrdinaryBacking<'_>,
        original_output_view: &wgpu::TextureView,
        route: DisplayRoute,
    ) -> Result<worldrunner_render_post::TerminalStagingClaim, pre_take::Refusal> {
        let display = self.unmapped_plain_display()?;
        let ordinary_backing = backing.texture;
        pre_take::validate(pre_take::TextureFacts {
            viewport: Viewport {
                width: ordinary_backing.width(),
                height: ordinary_backing.height(),
            },
            render_extent: backing.render_extent,
            format: ordinary_backing.format(),
            pinned_format: route.format,
            dimension: ordinary_backing.dimension(),
            layers: ordinary_backing.depth_or_array_layers(),
            mips: ordinary_backing.mip_level_count(),
            samples: ordinary_backing.sample_count(),
            usage: ordinary_backing.usage(),
            capture_matches: display.matches_route(route.extent, route.format),
            execution_backing_matches: backing.owned_by_execution,
            destination: if backing.presents {
                pre_take::Destination::Surface
            } else {
                pre_take::Destination::Offscreen
            },
            view_backing_matches: original_output_view.texture() == ordinary_backing,
        })?;
        Ok(display.readback().claim_terminal_staging())
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(in crate::renderer) fn paired_display_readback(
        &self,
    ) -> Result<&Readback, pre_take::Refusal> {
        Ok(self.unmapped_plain_display()?.readback())
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    fn unmapped_plain_display(&self) -> Result<&Capture, pre_take::Refusal> {
        pre_take::validate_state(pre_take::ProductState {
            display: self.display.is_some(),
            native_count: self.native.len(),
            term_count: self.terms.len(),
            completed: self.completed != RetainedCaptureProducts::default(),
            mapping_pending: self.display.as_ref().is_some_and(Capture::is_mapping),
        })?;
        self.display
            .as_ref()
            .ok_or(pre_take::Refusal::MissingDisplay)
    }

    /// Whether any output needs a stock scene attachment or a replay of its lighting.
    pub(in crate::renderer) fn requires_stock_scene(outputs: &[CaptureOutput]) -> bool {
        outputs.iter().any(|output| {
            output.term().is_some() || STOCK_ATTACHMENTS.iter().any(|(stock, _)| stock == output)
        })
    }
    pub(in crate::renderer) fn new(
        context: &GpuContext,
        output: crate::renderer::execution::OutputShape,
        scene: &wgpu::Texture,
        outputs: &[CaptureOutput],
        spare: Option<Capture>,
    ) -> Result<Self, ViewerError> {
        let display = if outputs.contains(&CaptureOutput::Srgb8) {
            Some(match spare {
                Some(image) if image.matches(output) => image,
                _ => Capture::for_output(context, output)?,
            })
        } else {
            None
        };
        let mut native = Vec::new();
        if outputs.contains(&CaptureOutput::LinearHdr) {
            if scene.format() != wgpu::TextureFormat::Rgba16Float || scene.sample_count() != 1 {
                return Err(ViewerError::UnsupportedScene("linear HDR source"));
            }
            native.push(Native::new(
                context,
                FeatureCapture::whole(scene),
                CaptureOutput::LinearHdr,
            )?);
        }
        let terms = Self::term_products(context, scene, outputs, &mut native)?;
        Ok(Self {
            terms,
            display,
            native,
            scene: None,
            completed: RetainedCaptureProducts::default(),
        })
    }
    fn term_products(
        context: &GpuContext,
        scene: &wgpu::Texture,
        outputs: &[CaptureOutput],
        native: &mut Vec<Native>,
    ) -> Result<Vec<worldrunner_render_scene::compositor::terms::TermCapture>, ViewerError> {
        let mut terms = Vec::new();
        for &output in outputs {
            if let Some(term) = output.term() {
                let capture = worldrunner_render_scene::compositor::terms::TermCapture::new(
                    context.device(),
                    context.submission().census(),
                    [scene.width(), scene.height()],
                    term,
                )
                .map_err(worldrunner_render_post::PostError::Memory)?;
                native.push(Native::new(
                    context,
                    FeatureCapture::whole(&capture.texture),
                    output,
                )?);
                terms.push(capture);
            }
        }
        Ok(terms)
    }
    pub(in crate::renderer) fn features(
        &mut self,
        context: &GpuContext,
        scheduler: &ConfiguredFrameRenderer,
        outputs: &[CaptureOutput],
    ) -> Result<(), ViewerError> {
        for (output, target) in STOCK_ATTACHMENTS {
            if outputs.contains(&output) {
                let texture =
                    scheduler
                        .feature_capture(target)
                        .ok_or(ViewerError::UnsupportedScene(
                            "admitted capture feature missing",
                        ))?;
                self.native.push(Native::new(context, texture, output)?);
            }
        }
        Ok(())
    }
    pub(in crate::renderer) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::Texture,
        _scene: &wgpu::Texture,
    ) -> Result<(), ViewerError> {
        if let Some(display) = &mut self.display {
            display.encode(encoder, output)?;
        }
        for native in &mut self.native {
            native.readback.encode_lanes_layer(
                encoder,
                &native.texture,
                native.lanes,
                native.columns,
                native.stride,
                native.layer,
            )?;
        }
        Ok(())
    }
    pub(in crate::renderer) fn bind_scene(
        &mut self,
        generation: u64,
        fitted_submission: Option<Submitted>,
    ) {
        self.scene = Some(SceneSource {
            generation,
            fitted_submission,
        });
    }

    pub(super) fn sample(
        &self,
        frame: u64,
        ordinal: u32,
        ticket: &worldrunner_render_gpu::flight::CompletionTicket,
    ) -> Result<crate::RetainedCaptureSample, ViewerError> {
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| ViewerError::Driver("encoded capture has no scene source".into()))?;
        let submission = ticket.submitted().serial();
        Ok(crate::RetainedCaptureSample {
            frame,
            ordinal,
            renderer_generation: scene.generation,
            // Without depth fitting the same encoder submits scene and readback together.
            scene_submission: scene
                .fitted_submission
                .as_ref()
                .unwrap_or(ticket.submitted())
                .serial(),
            submission,
        })
    }

    pub(in crate::renderer) fn begin(&mut self) -> Result<(), ViewerError> {
        if let Some(display) = &mut self.display {
            display.begin()?;
        }
        for native in &mut self.native {
            native.mapping = Some(native.readback.begin_async()?);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn mapped_pixel(value: u8) -> Self {
        Self {
            display: None,
            native: Vec::new(),
            terms: Vec::new(),
            scene: None,
            completed: RetainedCaptureProducts {
                srgb8: Some(worldrunner_render_scene::offscreen::RgbaImage {
                    viewport: Viewport {
                        width: 1,
                        height: 1,
                    },
                    pixels: vec![value; 4],
                }),
                ..Default::default()
            },
        }
    }
    pub(in crate::renderer) fn try_read(
        &mut self,
    ) -> Result<Option<RetainedCaptureProducts>, ViewerError> {
        if self.completed.srgb8.is_none()
            && let Some(display) = &mut self.display
        {
            self.completed.srgb8 = display.try_read()?;
            if self.completed.srgb8.is_none() {
                return Ok(None);
            }
        }
        for native in &mut self.native {
            if !native.collect(&mut self.completed)? {
                return Ok(None);
            }
        }
        Ok(Some(std::mem::take(&mut self.completed)))
    }
}

impl Products {
    pub(in crate::renderer) fn terms(
        &self,
    ) -> &[worldrunner_render_scene::compositor::terms::TermCapture] {
        &self.terms
    }

    pub(in crate::renderer) fn replay(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        resident: &super::super::Resident,
        scheduler: &ConfiguredFrameRenderer,
    ) -> Result<(), ViewerError> {
        for term in &self.terms {
            match resident {
                super::super::Resident::Plain(plain) => {
                    scheduler.encode_term_capture(device, encoder, term, &plain.gpu, None)?;
                }
                super::super::Resident::Shadowed(scene) => {
                    scene.encode_term_capture(device, encoder, term, scheduler)?;
                }
            }
        }
        Ok(())
    }
}
