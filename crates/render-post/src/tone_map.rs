use crate::{
    FrameTargets, FullscreenDescriptor, PostError, Resources, Stage, StageFactory, StageSet,
    StageTarget, fullscreen_pipeline,
};

/// Explicit display curve, applied after exposure and before attachment encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneMap {
    Reinhard,
    /// Clamped fitted ACES approximation by Krzysztof Narkowicz (2016).
    Filmic,
    /// Stephen Hill's matrix RRT/ODT fit, published in `BakingLab` under MIT:
    /// <https://github.com/TheRealMJP/BakingLab/blob/master/BakingLab/ACES.hlsl>.
    AcesFitted,
    /// No curve: exposed radiance clamped to [0, 1]. For frames that already hold display
    /// values, such as a game that draws its own finished screen.
    Clamp,
}

impl ToneMap {
    pub(crate) fn constant(self) -> f64 {
        match self {
            Self::Reinhard => 0.0,
            Self::Filmic => 1.0,
            Self::AcesFitted => 2.0,
            Self::Clamp => 3.0,
        }
    }
    /// Display-linear reference. Scene radiance is capped at 65,504 before exposure.
    /// Exposure must satisfy the output constructor's range.
    pub fn evaluate(self, radiance: f64, exposure: f64) -> f64 {
        self.evaluate_rgb([radiance; 3], exposure)[0]
    }

    /// RGB reference with the same scene input cap as [`Self::evaluate`].
    /// Matrix fitting mixes channels; scalar evaluation uses neutral RGB.
    pub fn evaluate_rgb(self, rgb: [f64; 3], exposure: f64) -> [f64; 3] {
        self.evaluate_exposed_rgb(rgb.map(|v| expose(scene_input(v), exposure)))
    }

    pub(crate) fn evaluate_exposed_rgb(self, rgb: [f64; 3]) -> [f64; 3] {
        if self == Self::AcesFitted {
            crate::aces::matrix_fit(rgb)
        } else {
            rgb.map(|v| self.evaluate_exposed(v))
        }
    }

    pub(crate) fn evaluate_exposed(self, x: f64) -> f64 {
        if x.is_nan() || x <= 0.0 {
            return 0.0;
        }
        match self {
            Self::Reinhard if x.is_infinite() => 1.0,
            Self::Reinhard => x / (1.0 + x),
            Self::Clamp => x.min(1.0),
            // The fitted curve exceeds one by x=16; saturation avoids quadratic overflow.
            Self::Filmic if x >= 16.0 => 1.0,
            Self::Filmic => crate::aces::fitted(x).clamp(0.0, 1.0),
            Self::AcesFitted => unreachable!("matrix fitting needs RGB"),
        }
    }
}

pub(crate) fn scene_input(radiance: f64) -> f64 {
    let max = f64::from(crate::bloom_policy::HALF_MAX);
    if radiance > max { max } else { radiance }
}

pub(crate) fn expose(radiance: f64, exposure: f64) -> f64 {
    if exposure == 0.0 || radiance.is_nan() || radiance <= 0.0 {
        0.0
    } else {
        radiance * exposure
    }
}

/// Fixed linear exposure followed by the selected display curve.
/// The sRGB attachment alone performs transfer encoding.
/// Negative radiance (including negative infinity) and NaN map to zero. Positive
/// infinity and values above 65,504 read as 65,504. Zero exposure maps all radiance to zero.
#[derive(Clone, Debug)]
pub struct ToneMapOutput {
    format: wgpu::TextureFormat,
    exposure: f64,
    tone_map: ToneMap,
    post: Option<Box<crate::hdr_post::HdrPost>>,
}
impl ToneMapOutput {
    pub fn new(
        format: wgpu::TextureFormat,
        exposure: f64,
        tone_map: ToneMap,
    ) -> Result<Self, PostError> {
        if !matches!(
            format,
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            return Err(PostError::CopyOutputFormat(format));
        }
        if !exposure.is_finite() || !(0.0..=4.0).contains(&exposure) {
            return Err(PostError::UnsupportedProfile("fixed exposure"));
        }
        Ok(Self {
            format,
            exposure,
            tone_map,
            post: None,
        })
    }

    pub fn with_effects(
        mut self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        settings: crate::HdrPostSettings,
    ) -> Result<Self, PostError> {
        settings.validate()?;
        if let Some(curve) = settings.tone_map {
            self.tone_map = curve;
        }
        self.post = if settings.enabled() {
            Some(Box::new(crate::hdr_post::HdrPost::new(
                device, census, &settings,
            )?))
        } else {
            None
        };
        Ok(self)
    }
    /// Rebind settings while retaining queue-ordered exposure and slot history.
    pub fn with_retained_effects(
        mut self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        settings: crate::HdrPostSettings,
        previous: Option<&Self>,
    ) -> Result<Self, PostError> {
        settings.validate()?;
        if let Some(curve) = settings.tone_map {
            self.tone_map = curve;
        }
        self.post = if let Some(post) = previous.and_then(|previous| previous.post.as_ref()) {
            let mut retained = post.clone();
            retained.set_settings(&settings);
            Some(retained)
        } else if settings.enabled() {
            Some(Box::new(crate::hdr_post::HdrPost::new(
                device, census, &settings,
            )?))
        } else {
            None
        };
        Ok(self)
    }
    pub fn has_effect_history(&self) -> bool {
        self.post.is_some()
    }
    /// Validate the effective delta (finite, 0..=10 seconds) before any upload.
    /// A fixed capture delta overrides host timing, including invalid host values.
    /// The upload is staged in the frame `encoder` records, so call this inside a
    /// `SubmissionAuthority` frame; without effects nothing is uploaded and no frame is needed.
    ///
    /// # Errors
    ///
    /// [`PostError::FrameDelta`] for an invalid delta; [`PostError::Frame`] with
    /// `TransactionError::Missing` outside a frame or `ForeignEncoder` for another encoder.
    /// Nothing is staged then.
    pub fn prepare_effects(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        delta: f32,
        reset: bool,
    ) -> Result<(), PostError> {
        if let Some(post) = &self.post {
            post.prepare(encoder, slot, delta, reset, 1.0)?;
        } else {
            crate::hdr_post::validate_delta(delta)?;
        }
        Ok(())
    }
    /// Uploads the TAA block of `slot`; `None` uploads zeros, so the resolve ignores history.
    /// Without effects there is nothing to upload to.
    ///
    /// # Errors
    ///
    /// [`PostError::Frame`] as for [`Self::prepare_effects`].
    pub fn prepare_taa(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        block: Option<&[u8; crate::TAA_UNIFORM_BYTES]>,
    ) -> Result<(), PostError> {
        self.post
            .as_ref()
            .map_or(Ok(()), |post| post.prepare_taa(encoder, slot, block))
    }
    /// Uploads the temporal block of `slot`. Without effects there is nothing to upload to.
    ///
    /// # Errors
    ///
    /// [`PostError::UnsupportedProfile`] for an invalid block, before anything is staged;
    /// [`PostError::Frame`] as for [`Self::prepare_effects`].
    pub fn prepare_temporal(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        block: &crate::TemporalBlock,
    ) -> Result<(), PostError> {
        self.post
            .as_ref()
            .map_or(Ok(()), |post| post.prepare_temporal(encoder, slot, block))
    }
    /// Selects which of the two temporal histories the next encoded frame writes: `odd` writes
    /// the second and reads the first, even does the reverse. The host passes the parity of the
    /// number of frames it has really submitted since the last reset, so a frame that was encoded
    /// and then cancelled does not change which history the next frame reads. A reset history
    /// starts even. Without effects there is nothing to select.
    pub fn select_history_parity(&self, odd: bool) {
        if let Some(post) = &self.post {
            post.select_history_parity(odd);
        }
    }
    /// Uploads the camera term of the temporal stage of `slot`. Without effects there is nothing
    /// to upload to. A slot that never receives one applies the object residual alone.
    ///
    /// # Errors
    ///
    /// [`PostError::Frame`] as for [`Self::prepare_effects`].
    pub fn prepare_temporal_camera(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        camera: crate::TemporalCamera,
    ) -> Result<(), PostError> {
        self.post.as_ref().map_or(Ok(()), |post| {
            post.prepare_temporal_camera(encoder, slot, camera)
        })
    }
    /// Native TAA's published depth history, for GPU readback tests.
    #[cfg(feature = "test-support")]
    pub fn taa_depth_history(&self) -> Option<wgpu::Texture> {
        self.post.as_ref()?.taa_depth_history()
    }

    #[cfg(test)]
    pub(crate) fn taa_history_size(&self) -> Option<[u32; 2]> {
        self.post
            .as_deref()
            .and_then(crate::hdr_post::HdrPost::taa_history_size)
    }
    /// Published exposure result for an admitted slot, suitable for asynchronous capture readback.
    pub fn exposure_buffer(&self, slot: usize) -> Option<&wgpu::Buffer> {
        self.post.as_ref().map(|post| &*post.exposure[slot])
    }
    /// Check a scene's f32 uniform against the compiled fixed multiplier.
    pub fn matches_exposure(&self, exposure: f32) -> bool {
        (f64::from(exposure) - self.exposure).abs()
            <= f64::from(f32::EPSILON) * self.exposure.max(1.0)
    }

    /// CPU reference in display-linear space, before the attachment's sRGB transfer.
    /// Exposure must satisfy the constructor's finite, nonnegative range. NaN and
    /// negative radiance map to zero; positive infinity and finite radiance above
    /// 65,504 are capped before exposure.
    pub fn evaluate(radiance: f64, exposure: f64) -> f64 {
        ToneMap::Reinhard.evaluate_exposed(expose(scene_input(radiance), exposure))
    }
    #[cfg(feature = "test-support")]
    pub(crate) fn destination_audit_owner(&self, config: crate::FrameConfig) -> bool {
        config.destination_audit_fixture() && self.tone_map == ToneMap::Clamp && self.post.is_none()
    }
}
impl StageFactory for ToneMapOutput {
    fn build_contours(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        _persistent: &Resources,
        slot: usize,
        contour: &crate::ContourComposite,
    ) -> Result<StageSet, PostError> {
        self.validate_config(device, targets.config())?;
        if let Some(post) = &self.post {
            return post.build(
                device,
                census,
                targets,
                slot,
                crate::hdr_post::PostDisplay {
                    format: self.format,
                    exposure: self.exposure,
                    tone_map: self.tone_map,
                    contour: Some(contour),
                },
            );
        }
        let exposure = census
            .create_buffer_init(
                device,
                "fixed contour output exposure binding",
                worldrunner_render_gpu::census::ResourceClass::Uniform,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("fixed contour output exposure binding"),
                    contents: &[0; 16],
                    usage: wgpu::BufferUsages::STORAGE,
                },
            )
            .map_err(PostError::from)?;
        let color = crate::scene_color::SceneColor::single(targets.resolved().clone());
        let scene = crate::hdr_taa::Scene {
            targets,
            color: &color,
            extent: targets.config().size,
        };
        let mut set = StageSet::default();
        crate::post_filters::Filters::new(device, census, &mut set).build(
            &scene,
            &crate::HdrPostSettings::default(),
            &exposure,
            (self.format, self.exposure, self.tone_map),
            Some(contour),
        )?;
        set.resources.buffers.push(exposure);
        Ok(set)
    }
    fn validate_config(
        &self,
        _: &wgpu::Device,
        config: crate::FrameConfig,
    ) -> Result<(), PostError> {
        if config.format != wgpu::TextureFormat::Rgba16Float {
            return Err(PostError::CopySourceFormat(config.format));
        }
        self.post
            .as_ref()
            .map_or_else(crate::HdrPostSettings::default, |post| post.settings)
            .validate_frame(config)
    }

    fn frame_slots(&self) -> usize {
        if self.post.is_some() { 3 } else { 1 }
    }
    fn needs_velocity(&self) -> bool {
        self.post
            .as_ref()
            .is_some_and(|post| post.settings.resolve.active_taa().is_some())
    }
    fn needs_temporal_masks(&self) -> bool {
        self.post.as_ref().is_some_and(|post| {
            post.settings.resolve.active_taa().is_some()
                && post
                    .settings
                    .upscale
                    .is_some_and(|upscale| upscale.mode == crate::UpscaleMode::Temporal)
        })
    }
    fn settle_build(&self, accepted: bool) {
        if let Some(post) = &self.post {
            post.settle_build(accepted);
        }
    }
    fn build_for_slot(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        persistent: &Resources,
        slot: usize,
    ) -> Result<StageSet, PostError> {
        self.validate_config(device, targets.config())?;
        if let Some(post) = &self.post {
            post.build(
                device,
                census,
                targets,
                slot,
                crate::hdr_post::PostDisplay {
                    format: self.format,
                    exposure: self.exposure,
                    tone_map: self.tone_map,
                    contour: None,
                },
            )
        } else {
            self.build(device, census, targets, persistent)
        }
    }
    fn build(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        _: &Resources,
    ) -> Result<StageSet, PostError> {
        self.validate_config(device, targets.config())?;
        if let Some(post) = &self.post {
            return post.build(
                device,
                census,
                targets,
                0,
                crate::hdr_post::PostDisplay {
                    format: self.format,
                    exposure: self.exposure,
                    tone_map: self.tone_map,
                    contour: None,
                },
            );
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fixed exposure and display curve"),
            source: wgpu::ShaderSource::Wgsl(crate::aces::shader(include_str!("tone_map.wgsl"))),
        });
        let layout = output_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("HDR output"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = fullscreen_pipeline(
            device,
            FullscreenDescriptor {
                label: Some("HDR output"),
                layout: &pipeline_layout,
                module: &module,
                vertex_entry: "vertex",
                fragment_entry: "fragment",
                format: self.format,
                constants: &[
                    ("EXPOSURE", self.exposure),
                    ("CURVE", self.tone_map.constant()),
                ],
            },
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("HDR output"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(targets.resolved()),
            }],
        });
        Ok(StageSet {
            stages: vec![Stage::fullscreen(
                crate::StageId::new("tone", 0),
                &pipeline,
                &[&group],
                StageTarget::Output,
            )],
            resources: Resources::default(),
        })
    }
}

fn output_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("HDR output source"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_exposure_curve_and_invalid_profiles() {
        for (radiance, exposure, expected) in [
            (0.0, 2.0, 0.0),
            (1.0, 1.0, 0.5),
            (4.0, 0.5, 2.0 / 3.0),
            (-1.0, 1.0, 0.0),
            (10.0, 0.0, 0.0),
            (f64::INFINITY, 1.0, 65_504.0 / 65_505.0),
            (f64::NEG_INFINITY, 1.0, 0.0),
            (f64::NAN, 1.0, 0.0),
            (f64::INFINITY, 0.0, 0.0),
            (f64::NEG_INFINITY, 0.0, 0.0),
            (f64::NAN, 0.0, 0.0),
            (f64::MAX, 4.0, 262_016.0 / 262_017.0),
        ] {
            assert!((ToneMapOutput::evaluate(radiance, exposure) - expected).abs() < 1e-12);
        }
        for exposure in [-1.0, f64::NAN, f64::INFINITY, 4.1] {
            assert!(
                ToneMapOutput::new(
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    exposure,
                    ToneMap::Reinhard
                )
                .is_err()
            );
        }
        assert!(
            ToneMapOutput::new(wgpu::TextureFormat::Rgba8UnormSrgb, 1.0, ToneMap::Filmic).is_ok()
        );
    }

    #[test]
    fn clamp_shows_exposed_radiance_unchanged_up_to_one() {
        for (radiance, exposure, expected) in [
            (0.25, 1.0, 0.25),
            (0.75, 1.0, 0.75),
            (0.75, 2.0, 1.0),
            (4.0, 0.5, 1.0),
            (-1.0, 1.0, 0.0),
            (f64::INFINITY, 1.0, 1.0),
            (f64::NAN, 1.0, 0.0),
            (0.5, 0.0, 0.0),
        ] {
            assert_eq!(
                ToneMap::Clamp.evaluate(radiance, exposure).to_bits(),
                f64::to_bits(expected),
                "{radiance} at {exposure}"
            );
        }
    }
}
