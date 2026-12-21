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
        let resolve = settings.resolve;
        let upscale = settings.upscale.filter(|_| {
            targets.config().size != targets.config().output_extent()
                && !settings.reconstructs_temporally(targets.config())
        });
        let native_rcas = settings
            .temporal_rcas(targets.config())
            .or_else(|| settings.native_rcas.filter(|_| upscale.is_none()));
        let resolved = resolve.schedules_pass();
        let display_format = if native_rcas.is_some() && !resolved && settings.sharpen.is_none() {
            wgpu::TextureFormat::Rgba32Float
        } else {
            settings.display_format()
        };
        let later_requested =
            resolved || settings.sharpen.is_some() || upscale.is_some() || native_rcas.is_some();
        let ldr = (later_requested || contour.is_some())
            .then(|| self.display_texture(scene.extent, display_format));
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
        let later = LaterStages {
            reuse_tone: settings.reuse_tone_for_cas(targets.config()),
            extent: scene.extent,
            resolve,
            sharpen: settings.sharpen,
            upscale,
            native_rcas,
        };
        let composited = if let Some(contour) = contour {
            let view = later_requested.then(|| self.display_texture(scene.extent, display_format));
            let target = view
                .as_ref()
                .map_or(StageTarget::Output, |v| StageTarget::Texture(v.clone()));
            let format = if later_requested {
                display_format
            } else {
                output_format
            };
            contour.append(
                self.device,
                self.set,
                ldr.as_ref().expect("contour tone input"),
                (format, target),
            )?;
            view
        } else {
            None
        };
        self.finish(
            targets,
            later,
            composited.as_ref().or(ldr.as_ref()),
            output_format,
        )?;
        Ok(())
    }
    /// Resolve, sharpen and upscale, in that order. Each stage reads the one before it and
    /// the last writes the output; an intermediate exists only between two scheduled stages.
    fn finish(
        &mut self,
        targets: &FrameTargets,
        later: LaterStages,
        ldr: Option<&wgpu::TextureView>,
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
            .then(|| self.display_texture(size, resolve_format));
        let sharpen_format = if later.native_rcas.is_some() {
            wgpu::TextureFormat::Rgba32Float
        } else {
            wgpu::TextureFormat::Rgba16Float
        };
        let sharpened = (sharpening && final_filter).then(|| {
            // FXAA finished reading tone into a distinct target. CAS reads that
            // target and writes the entire tone texture before the upscale reads it.
            if later.reuse_tone {
                ldr.expect("active FXAA has a tone target").clone()
            } else {
                self.display_texture(size, sharpen_format)
            }
        });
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
            self.resolve_pass(later.resolve, ldr.unwrap(), size, output)?;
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
            let source = resolved.as_ref().or(ldr).unwrap();
            crate::cas::append(self.device, self.set, source, cas, output);
        }
        if final_filter {
            self.final_filter(
                targets,
                later,
                sharpened.as_ref().or(resolved.as_ref()).or(ldr).unwrap(),
                format,
            );
        }
        Ok(())
    }
    fn final_filter(
        &mut self,
        targets: &FrameTargets,
        later: LaterStages,
        source: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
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
            );
        }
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
    ) -> wgpu::TextureView {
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
        )
        .expect("display texture allocation");
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.set.resources.textures.push(texture);
        view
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
                crate::BloomKernel::Tent => Ok(self.bloom(scene, b)),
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
    fn bloom(&mut self, scene: &Scene<'_>, b: crate::Bloom) -> wgpu::TextureView {
        let mut levels = Vec::new();
        let mut size = scene.extent;
        let first = self.texture(size);
        self.filter(
            "prefilter",
            0,
            Read::Scene(scene.color),
            None,
            &[("THRESHOLD", b.threshold.into()), ("KNEE", b.knee.into())],
            &first,
        );
        levels.push(first);
        for level in 1..b.levels {
            if size == [1, 1] {
                break;
            }
            size = [size[0].div_ceil(2), size[1].div_ceil(2)];
            let next = self.texture(size);
            self.filter(
                "downsample",
                level,
                Read::View(levels.last().unwrap()),
                None,
                &[],
                &next,
            );
            levels.push(next);
        }
        let mut bloom = levels.pop().unwrap();
        for (level, high) in levels.iter().enumerate().rev() {
            let next = self.texture([high.texture().width(), high.texture().height()]);
            self.filter(
                "upsample",
                u32::try_from(level).unwrap(),
                Read::View(high),
                Some(&bloom),
                &[],
                &next,
            );
            bloom = next;
        }
        bloom
    }
    fn filter(
        &mut self,
        entry: &'static str,
        level: u32,
        source: Read<'_>,
        lower: Option<&wgpu::TextureView>,
        constants: &[(&str, f64)],
        target: &wgpu::TextureView,
    ) {
        self.pass(FilterPass {
            entry,
            level,
            source,
            lower: lower.map(Read::View),
            exposure: None,
            constants,
            format: wgpu::TextureFormat::Rgba16Float,
            target: StageTarget::Texture(target.clone()),
        });
    }
    fn texture(&mut self, size: [u32; 2]) -> wgpu::TextureView {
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
