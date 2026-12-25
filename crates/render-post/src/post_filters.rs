use crate::hdr_taa::Scene;
use crate::scene_color::{self, Read};
use crate::{FrameTargets, HdrPostSettings, StageOutput, StageSet, StageTarget};

pub(crate) struct Filters<'a> {
    pub device: &'a wgpu::Device,
    pub census: &'a worldrunner_render_gpu::census::MemoryCensus,
    pub set: &'a mut StageSet,
    module: wgpu::ShaderModule,
}
/// The stages that run on the display-referred image after tone mapping.
#[derive(Clone, Copy)]
struct LaterStages {
    reuse_tone: bool,
    extent: [u32; 2],
    resolve: crate::PostResolve,
    sharpen: Option<crate::CasSettings>,
    upscale: Option<crate::UpscaleSettings>,
    native_rcas: Option<crate::NativeRcasSettings>,
}
struct FilterPass<'a> {
    entry: &'static str,
    level: u32,
    source: Read<'a>,
    lower: Option<Read<'a>>,
    exposure: Option<&'a wgpu::Buffer>,
    constants: &'a [(&'a str, f64)],
    format: wgpu::TextureFormat,
    target: StageTarget,
}
struct BloomFilter<'a> {
    entry: &'static str,
    level: u32,
    source: Read<'a>,
    lower: Option<&'a wgpu::TextureView>,
    constants: &'a [(&'a str, f64)],
    target: &'a wgpu::TextureView,
}
impl<'a> Filters<'a> {
    pub fn new(
        device: &'a wgpu::Device,
        census: &'a worldrunner_render_gpu::census::MemoryCensus,
        set: &'a mut StageSet,
    ) -> Self {
        Self {
            device,
            census,
            set,
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("HDR post filters"),
                source: wgpu::ShaderSource::Wgsl(crate::aces::shader(include_str!(
                    "post_filters.wgsl"
                ))),
            }),
        }
    }
    pub fn build(
        &mut self,
        scene: &Scene<'_>,
        settings: &HdrPostSettings,
        exposure: &wgpu::Buffer,
        output: (wgpu::TextureFormat, f64, crate::ToneMap),
        contour: Option<&crate::ContourComposite>,
    ) -> Result<(), crate::PostError> {
        let (output_format, fixed_exposure, tone_map) = output;
        let targets = scene.targets;
        let bloom = self.bloom_source(scene, settings, exposure, fixed_exposure)?;
        let constants = tone_constants(settings, fixed_exposure, tone_map);
        let (later, display_format, later_requested) =
            later_stages(settings, targets, scene.extent);
        let ldr = (later_requested || contour.is_some())
            .then(|| self.display_texture(scene.extent, display_format))
            .transpose()?;
        self.pass(FilterPass {
            entry: "tone",
            level: 0,
            source: Read::Scene(scene.color),
            lower: Some(bloom.as_ref().map_or(Read::Scene(scene.color), Read::View)),
            exposure: Some(exposure),
            constants: &constants,
            format: ldr.as_ref().map_or(output_format, |_| display_format),
            target: ldr
                .as_ref()
                .map_or(StageTarget::Output, |v| StageTarget::Texture(v.clone())),
        });
        // Without a tone target the tone pass wrote the output, and nothing follows it.
        let Some(ldr) = ldr else {
            return Ok(());
        };
        let composited = if let Some(contour) = contour {
            let view = later_requested
                .then(|| self.display_texture(scene.extent, display_format))
                .transpose()?;
            let target = view
                .as_ref()
                .map_or(StageTarget::Output, |v| StageTarget::Texture(v.clone()));
            let format = if later_requested {
                display_format
            } else {
                output_format
            };
            contour.append(self.device, self.set, &ldr, (format, target))?;
            view
        } else {
            None
        };
        if later_requested {
            let source = composited.as_ref().unwrap_or(&ldr);
            self.finish(targets, later, source, output_format)?;
        }
        Ok(())
    }
    /// Resolve, sharpen and upscale, in that order. Each stage reads the one before it and
    /// the last writes the output; an intermediate exists only between two scheduled stages.
    fn finish(
        &mut self,
        targets: &FrameTargets,
        later: LaterStages,
        ldr: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::PostError> {
        let size = later.extent;
        let resolving = later.resolve.schedules_pass();
        let sharpening = later.sharpen.is_some();
        let final_filter = later.upscale.is_some() || later.native_rcas.is_some();
        // A resolve feeding only an upscale keeps its Rgba32Float intermediate. One feeding
        // sharpening writes the new, narrower Rgba16Float intermediate.
        let resolve_format = if sharpening {
            wgpu::TextureFormat::Rgba16Float
        } else {
            wgpu::TextureFormat::Rgba32Float
        };
        let resolved = (resolving && (sharpening || final_filter))
            .then(|| self.display_texture(size, resolve_format))
            .transpose()?;
        let sharpen_format = if later.native_rcas.is_some() {
            wgpu::TextureFormat::Rgba32Float
        } else {
            wgpu::TextureFormat::Rgba16Float
        };
        let sharpened = (sharpening && final_filter)
            .then(|| {
                // FXAA finished reading tone into a distinct target. CAS reads that
                // target and writes the entire tone texture before the upscale reads it.
                if later.reuse_tone {
                    Ok(ldr.clone())
                } else {
                    self.display_texture(size, sharpen_format)
                }
            })
            .transpose()?;
        if resolving {
            let output = resolved.as_ref().map_or_else(
                || StageOutput {
                    format,
                    target: StageTarget::Output,
                },
                |v| StageOutput {
                    format: resolve_format,
                    target: StageTarget::Texture(v.clone()),
                },
            );
            self.resolve_pass(later.resolve, ldr, size, output)?;
        }
        if let Some(cas) = later.sharpen {
            let output = sharpened.as_ref().map_or_else(
                || StageOutput {
                    format,
                    target: StageTarget::Output,
                },
                |v| StageOutput {
                    format: sharpen_format,
                    target: StageTarget::Texture(v.clone()),
                },
            );
            let source = resolved.as_ref().unwrap_or(ldr);
            crate::cas::append(self.device, self.set, source, cas, output);
        }
        if final_filter {
            self.final_filter(
                targets,
                later,
                sharpened.as_ref().or(resolved.as_ref()).unwrap_or(ldr),
                format,
            )?;
        }
        Ok(())
    }
    fn final_filter(
        &mut self,
        targets: &FrameTargets,
        later: LaterStages,
        source: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::PostError> {
        if let Some(settings) = later.native_rcas {
            crate::upscale::append_native(self.device, self.set, source, settings, format);
        }
        if let Some(settings) = later.upscale {
            crate::upscale::append(
                self.device,
                self.census,
                self.set,
                source,
                targets.config().output_extent(),
                &crate::SpatialUpscale {
                    settings,
                    output_format: format,
                },
            )?;
        }
        Ok(())
    }
    fn resolve_pass(
        &mut self,
        resolve: crate::PostResolve,
        source: &wgpu::TextureView,
        size: [u32; 2],
        output: StageOutput,
    ) -> Result<(), crate::PostError> {
        if let Some(crate::FxaaSettings { strength, quality }) = resolve.active_fxaa() {
            self.pass(FilterPass {
                entry: "fxaa",
                level: 0,
                source: Read::View(source),
                lower: None,
                exposure: None,
                constants: &quality.constants(strength),
                format: output.format,
                target: output.target,
            });
        } else if let Some(smaa) = resolve.active_smaa() {
            crate::smaa_gpu::append(
                self.device,
                self.census,
                self.set,
                source,
                size,
                smaa,
                output,
            )?;
        } else if let Some(cmaa2) = resolve.active_cmaa2() {
            crate::cmaa2_gpu::append(
                self.device,
                self.census,
                self.set,
                source,
                size,
                cmaa2,
                output,
            )?;
        }
        Ok(())
    }
    fn display_texture(
        &mut self,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::TextureView, crate::PostError> {
        let label = if format == wgpu::TextureFormat::Rgba32Float {
            "native RCAS input"
        } else {
            "display-linear post input"
        };
        let texture = crate::targets::color_texture_with_census(
            self.device,
            self.census,
            label,
            size,
            format,
        )?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.set.resources.textures.push(texture);
        Ok(view)
    }
    /// The bloom the tone pass adds, if any; without bloom the tone pass binds the scene colour.
    fn bloom_source(
        &mut self,
        scene: &Scene<'_>,
        settings: &HdrPostSettings,
        exposure: &wgpu::Buffer,
        fixed: f64,
    ) -> Result<Option<wgpu::TextureView>, crate::PostError> {
        settings
            .bloom
            .map(|b| match settings.bloom_kernel {
                crate::BloomKernel::Tent => self.bloom(scene, b),
                crate::BloomKernel::SeparablePyramid(levels) => {
                    let fixed_buffer = (settings.adaptive.is_none()
                        && matches!(b.policies.extraction, crate::BrightExtraction::ToneCurve(_)))
                    .then(|| {
                        self.census
                            .create_buffer_init(
                                self.device,
                                "stock fixed bloom exposure",
                                worldrunner_render_gpu::census::ResourceClass::Uniform,
                                &wgpu::util::BufferInitDescriptor {
                                    label: Some("stock fixed bloom exposure"),
                                    contents: &1.0_f32.to_le_bytes(),
                                    usage: wgpu::BufferUsages::STORAGE,
                                },
                            )
                            .map_err(crate::PostError::from)
                    })
                    .transpose()?;
                    let view = crate::gaussian_gpu::GaussianPyramid::new(
                        self.device,
                        self.census,
                        self.set,
                    )
                    .build(
                        scene.color,
                        b,
                        &levels,
                        Some((
                            fixed_buffer.as_deref().unwrap_or(exposure),
                            if fixed_buffer.is_some() { fixed } else { 1.0 },
                        )),
                    )?;
                    if let Some(buffer) = fixed_buffer {
                        self.set.resources.buffers.push(buffer);
                    }
                    Ok(view)
                }
            })
            .transpose()
    }
    fn bloom(
        &mut self,
        scene: &Scene<'_>,
        b: crate::Bloom,
    ) -> Result<wgpu::TextureView, crate::PostError> {
        let mut higher = Vec::new();
        let mut size = scene.extent;
        let first = self.texture(size)?;
        self.filter(&BloomFilter {
            entry: "prefilter",
            level: 0,
            source: Read::Scene(scene.color),
            lower: None,
            constants: &[("THRESHOLD", b.threshold.into()), ("KNEE", b.knee.into())],
            target: &first,
        });
        let mut bloom = first;
        for level in 1..b.levels {
            if size == [1, 1] {
                break;
            }
            size = [size[0].div_ceil(2), size[1].div_ceil(2)];
            let next = self.texture(size)?;
            self.filter(&BloomFilter {
                entry: "downsample",
                level,
                source: Read::View(&bloom),
                lower: None,
                constants: &[],
                target: &next,
            });
            higher.push((level - 1, std::mem::replace(&mut bloom, next)));
        }
        for (level, high) in higher.iter().rev() {
            let next = self.texture([high.texture().width(), high.texture().height()])?;
            self.filter(&BloomFilter {
                entry: "upsample",
                level: *level,
                source: Read::View(high),
                lower: Some(&bloom),
                constants: &[],
                target: &next,
            });
            bloom = next;
        }
        Ok(bloom)
    }
    fn filter(&mut self, filter: &BloomFilter<'_>) {
        self.pass(FilterPass {
            entry: filter.entry,
            level: filter.level,
            source: filter.source,
            lower: filter.lower.map(Read::View),
            exposure: None,
            constants: filter.constants,
            format: wgpu::TextureFormat::Rgba16Float,
            target: StageTarget::Texture(filter.target.clone()),
        });
    }
    fn texture(&mut self, size: [u32; 2]) -> Result<wgpu::TextureView, crate::PostError> {
        self.set.resources.texture_view(
            self.device,
            self.census,
            "HDR post intermediate",
            size,
            wgpu::TextureFormat::Rgba16Float,
        )
    }
    fn pass(&mut self, p: FilterPass<'_>) {
        let pipeline = crate::fullscreen_pipeline::build(
            self.device,
            &self.module,
            p.entry,
            p.entry,
            p.constants,
            &[Some(p.format.into())],
        );
        let reads: Vec<Read<'_>> = std::iter::once(p.source).chain(p.lower).collect();
        let groups: Vec<_> = (0..scene_color::variants(&reads))
            .map(|variant| self.bind_group(&p, &pipeline, variant))
            .collect();
        self.set.stages.push(scene_color::fullscreen_stage(
            crate::StageId::new(p.entry, p.level),
            &pipeline,
            &reads,
            &groups,
            p.target,
        ));
    }
    /// The bind group of `p` reading the scene colour of `variant`.
    fn bind_group(
        &self,
        p: &FilterPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        variant: usize,
    ) -> wgpu::BindGroup {
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(p.source.view(variant)),
        }];
        if let Some(lower) = p.lower {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(lower.view(variant)),
            });
        }
        if let Some(exposure) = p.exposure {
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: exposure.as_entire_binding(),
            });
        }
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(p.entry),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }
}

fn later_stages(
    settings: &HdrPostSettings,
    targets: &FrameTargets,
    extent: [u32; 2],
) -> (LaterStages, wgpu::TextureFormat, bool) {
    let resolve = settings.resolve;
    let upscale = settings.upscale.filter(|_| {
        targets.config().size != targets.config().output_extent()
            && !settings.reconstructs_temporally(targets.config())
    });
    let native_rcas = settings
        .temporal_rcas(targets.config())
        .or_else(|| settings.native_rcas.filter(|_| upscale.is_none()));
    let resolved = resolve.schedules_pass();
    let format = if native_rcas.is_some() && !resolved && settings.sharpen.is_none() {
        wgpu::TextureFormat::Rgba32Float
    } else {
        settings.display_format()
    };
    let requested =
        resolved || settings.sharpen.is_some() || upscale.is_some() || native_rcas.is_some();
    (
        LaterStages {
            reuse_tone: settings.reuse_tone_for_cas(targets.config()),
            extent,
            resolve,
            sharpen: settings.sharpen,
            upscale,
            native_rcas,
        },
        format,
        requested,
    )
}

fn tone_constants(
    settings: &HdrPostSettings,
    exposure: f64,
    tone_map: crate::ToneMap,
) -> Vec<(&'static str, f64)> {
    let mut constants = vec![
        (
            "GAUSSIAN",
            f64::from(u8::from(matches!(
                settings.bloom_kernel,
                crate::BloomKernel::SeparablePyramid(_)
            ))),
        ),
        ("FIXED", exposure),
        ("CURVE", tone_map.constant()),
        ("ADAPTIVE", f64::from(u8::from(settings.adaptive.is_some()))),
        (
            "INTENSITY",
            settings.bloom.map_or(0.0, |b| f64::from(b.intensity)),
        ),
    ];
    constants.extend(crate::exposure_policy::output_constants(settings.adaptive));
    constants.extend(settings.grading.constants());
    constants.push((
        "GRADE_COMPOSITION",
        f64::from(u8::from(settings.grading != crate::ColorGrading::default())),
    ));
    constants
}
