use crate::scene_color::{self, Read, SceneColor};
use crate::{Bloom, GaussianLevel, PostError, StageId, StageSet, StageTarget};
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

pub(crate) struct GaussianPyramid<'a> {
    device: &'a wgpu::Device,
    census: &'a MemoryCensus,
    set: &'a mut StageSet,
    module: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
}

#[derive(Clone, Copy)]
struct BlurLevel<'a> {
    index: u32,
    level: GaussianLevel,
    policies: crate::BloomPolicies,
    target: &'a wgpu::TextureView,
    scratch: &'a wgpu::TextureView,
    lower: Option<&'a wgpu::TextureView>,
}

#[derive(Clone, Copy)]
struct Pass<'a> {
    entry: &'static str,
    level: u32,
    source: Read<'a>,
    lower: Option<&'a wgpu::TextureView>,
    weights: Option<&'a wgpu::Buffer>,
    exposure: Option<&'a wgpu::Buffer>,
    filtered: bool,
    target: &'a wgpu::TextureView,
    constants: &'a [(&'a str, f64)],
}

impl<'a> GaussianPyramid<'a> {
    pub fn new(device: &'a wgpu::Device, census: &'a MemoryCensus, set: &'a mut StageSet) -> Self {
        Self {
            device,
            census,
            set,
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("separable Gaussian pyramid"),
                source: wgpu::ShaderSource::Wgsl(crate::aces::shader(include_str!(
                    "gaussian.wgsl"
                ))),
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Gaussian bilinear clamp"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    pub fn build(
        &mut self,
        source: &SceneColor,
        bloom: Bloom,
        levels: &[GaussianLevel; 8],
        exposure: Option<(&wgpu::Buffer, f64)>,
    ) -> Result<wgpu::TextureView, crate::PostError> {
        let extents = crate::gaussian_extents(
            [
                source.view(0).texture().width(),
                source.view(0).texture().height(),
            ],
            bloom.levels,
            bloom.policies.terminal,
        )?;
        let mut pyramid = Vec::new();
        for (index, size) in (0_u32..).zip(extents) {
            let target = self.texture(size)?;
            let read = pyramid.last().map_or(Read::Scene(source), Read::View);
            self.reduce_level(index, read, &target, bloom, exposure);
            pyramid.push(target);
        }
        let mut lower = None;
        let indexed: Vec<_> = (0_u32..).zip(&pyramid).collect();
        for &(index, target) in indexed
            .iter()
            .rev()
            .take((bloom.levels - bloom.policies.selection.first_blurred) as usize)
        {
            let scratch = self.texture([target.texture().width(), target.texture().height()])?;
            self.blur_level(BlurLevel {
                index,
                level: levels[index as usize],
                policies: bloom.policies,
                target,
                scratch: &scratch,
                lower: lower.as_ref(),
            })?;
            lower = Some(target.clone());
        }
        usize::try_from(bloom.policies.selection.output)
            .ok()
            .and_then(|output| pyramid.get(output))
            .cloned()
            .ok_or(crate::PostError::UnsupportedProfile(
                "Gaussian bloom output level",
            ))
    }

    fn reduce_level(
        &mut self,
        index: u32,
        source: Read<'_>,
        target: &wgpu::TextureView,
        bloom: Bloom,
        exposure: Option<(&wgpu::Buffer, f64)>,
    ) {
        let mut constants = super::bloom_builder::bright_constants(bloom);
        constants.push(("HOST_EXPOSURE", exposure.map_or(1.0, |(_, scale)| scale)));
        let filtered = bloom.policies.reduction == crate::BloomReduction::QuarterTexelAfterAverage;
        let tone = matches!(
            bloom.policies.extraction,
            crate::BrightExtraction::ToneCurve(_)
        );
        let entry = match (index == 0, filtered, tone) {
            (true, _, true) => "gaussian_tone_bright",
            (true, true, false) => "gaussian_filtered_bright",
            (false, true, _) => "gaussian_filtered_downsample",
            (true, false, false) => "gaussian_bright",
            (false, false, _) => "gaussian_downsample",
        };
        if index == 0 {
            constants.push(("SCENE_INPUT", 1.0));
        }
        self.pass(Pass {
            entry,
            level: index,
            source,
            target,
            lower: None,
            weights: None,
            exposure: if index == 0 && tone {
                exposure.map(|(buffer, _)| buffer)
            } else {
                None
            },
            filtered: filtered || (index == 0 && tone),
            constants: &constants,
        });
    }

    fn blur_level(&mut self, blur: BlurLevel<'_>) -> Result<(), PostError> {
        let BlurLevel {
            index,
            level,
            policies,
            target,
            scratch,
            lower,
        } = blur;
        let weights_for = |extent| policies.kernel.weights(level.radius, extent);
        let horizontal = self.weight_buffer(&weights_for(target.texture().width())?)?;
        let vertical = (policies.kernel != crate::GaussianKernelRule::RadiusThird)
            .then(|| {
                weights_for(target.texture().height())
                    .and_then(|weights| self.weight_buffer(&weights))
            })
            .transpose()?;
        for (entry, extent, source, destination) in [
            (
                "gaussian_horizontal",
                target.texture().width(),
                target,
                scratch,
            ),
            (
                "gaussian_vertical",
                target.texture().height(),
                scratch,
                target,
            ),
        ] {
            let weights = weights_for(extent)?;
            let buffer = if entry == "gaussian_vertical" {
                vertical.as_ref().unwrap_or(&horizontal)
            } else {
                &horizontal
            };
            let constants = blur_constants(
                level,
                u32::try_from(weights.taps.len())
                    .map_err(|_| crate::PostError::UnsupportedProfile("Gaussian bloom radius"))?,
                policies.tint_pass,
                lower.is_some(),
            );
            self.pass(Pass {
                entry,
                level: index,
                source: Read::View(source),
                lower,
                weights: Some(buffer),
                exposure: None,
                filtered: true,
                target: destination,
                constants: &constants,
            });
        }
        self.set.resources.buffers.push(horizontal);
        self.set.resources.buffers.extend(vertical);
        Ok(())
    }

    fn weight_buffer(
        &self,
        weights: &crate::GaussianWeights,
    ) -> Result<Tracked<wgpu::Buffer>, PostError> {
        let mut data = vec![0.0_f32; crate::gaussian::GAUSSIAN_TAP_CAPACITY * 2];
        data[1] = weights.center;
        for (pair, tap) in data[2..].chunks_exact_mut(2).zip(&weights.taps) {
            pair.copy_from_slice(&[tap.offset, tap.weight]);
        }
        let bytes: Vec<_> = data.into_iter().flat_map(f32::to_le_bytes).collect();
        self.census
            .create_buffer_init(
                self.device,
                "Gaussian folded weights",
                ResourceClass::Uniform,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("Gaussian folded weights"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::STORAGE,
                },
            )
            .map_err(PostError::from)
    }

    fn texture(&mut self, size: [u32; 2]) -> Result<wgpu::TextureView, crate::PostError> {
        self.set.resources.texture_view(
            self.device,
            self.census,
            "Gaussian level",
            size,
            wgpu::TextureFormat::Rgba16Float,
        )
    }

    fn pass(&mut self, p: Pass<'_>) {
        let pipeline = crate::fullscreen_pipeline::build(
            self.device,
            &self.module,
            p.entry,
            p.entry,
            p.constants,
            &[Some(wgpu::TextureFormat::Rgba16Float.into())],
        );
        let reads = [p.source];
        let groups: Vec<_> = (0..scene_color::variants(&reads))
            .map(|variant| self.bind_group(&p, &pipeline, p.source.view(variant)))
            .collect();
        self.set.stages.push(scene_color::fullscreen_stage(
            StageId::new(p.entry, p.level),
            &pipeline,
            &reads,
            &groups,
            StageTarget::Texture(p.target.clone()),
        ));
    }

    fn bind_group(
        &self,
        p: &Pass<'_>,
        pipeline: &wgpu::RenderPipeline,
        source: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(source),
        }];
        if p.filtered {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
        }
        if let Some(buffer) = p.weights {
            entries.push(wgpu::BindGroupEntry {
                binding: 3,
                resource: buffer.as_entire_binding(),
            });
        }
        if let Some(buffer) = p.exposure {
            entries.push(wgpu::BindGroupEntry {
                binding: 4,
                resource: buffer.as_entire_binding(),
            });
        }
        // The lower binding is live only for the vertical entry, including its terminal level.
        if p.entry == "gaussian_vertical" {
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(p.lower.unwrap_or(source)),
            });
        }
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(p.entry),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }
}

fn blur_constants(
    level: GaussianLevel,
    tap_count: u32,
    tint_pass: crate::BloomTintPass,
    fold: bool,
) -> [(&'static str, f64); 7] {
    [
        ("TAPS", f64::from(tap_count)),
        ("TINT_R", level.tint[0].into()),
        ("TINT_G", level.tint[1].into()),
        ("TINT_B", level.tint[2].into()),
        ("WEIGHT", level.weight.into()),
        (
            "HORIZONTAL_TINT",
            f64::from(u8::from(tint_pass == crate::BloomTintPass::Horizontal)),
        ),
        ("FOLD", f64::from(u8::from(fold))),
    ]
}
