//! Planar water reads immutable opaque snapshots and writes surface depth.
#[cfg(test)]
mod device_depth_tests;
mod endpoint;
mod geometry;
mod optics;
pub(crate) mod planning;
mod program;
pub(crate) mod receivers;
pub(crate) mod shadow_filter;
#[cfg(test)]
pub(crate) mod shadow_probe;
mod shadow_response;
pub(crate) mod snapshots;
pub(crate) mod surface;
mod terms;
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
mod tests;
mod vertex_seeds;

pub(crate) use geometry::allocations;
pub(crate) const STAGING_BYTES: u64 = 560 + crate::frame::FRAME_UNIFORM_BYTES as u64;
pub(crate) const UNIFORM_BYTES: u64 = 768 + crate::frame::FRAME_UNIFORM_BYTES as u64;

use crate::frame::FrameUniform;
use crate::renderer::depth::DepthMode;
use crate::shader::rewrite::ShaderRewrite;
use geometry::Body;
use snapshots::Snapshots;
use worldrunner_render_plan::SceneWaterBody;
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, FeatureDeclaration, FrameError, PassDeclaration, PassEntry,
    PassSlot, PlanningViews, PreparedFeature, ResourceRef,
};

/// What the registered water feature draws in the current frame: the frame's prepared water. A
/// renderer whose game draws the water registers no feature, so this is read only while the
/// stock passes draw it.
#[derive(Default)]
pub(crate) struct WaterState {
    pub input: Option<WaterInput>,
}

pub(crate) struct WaterInput {
    pub opaque: PassEntry,
    pub feature: WaterFeature,
}

pub(crate) struct WaterRegistration {
    pub state: std::sync::Arc<parking_lot::RwLock<WaterState>>,
    pub samples: u32,
}
impl worldrunner_render_post::FrameFeature for WaterRegistration {
    fn declare(&self) -> FeatureDeclaration {
        let mut declaration = FeatureDeclaration::new(PassSlot::TransparentWater);
        declaration.passes[0].samples = self.samples;
        declaration.passes[0].color_format = Some(wgpu::TextureFormat::Rgba16Float);
        declaration.passes[0].depth_format = Some(wgpu::TextureFormat::Depth32Float);
        declaration.passes[0].reads = vec![
            ResourceRef::new("opaque snapshot color"),
            ResourceRef::new("opaque snapshot depth"),
        ];
        declaration.effects.push("water");
        declaration
    }
    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let state = self.state.read();
        let input = state
            .input
            .as_ref()
            .ok_or(FrameError::WaterSettings("missing frame input"))?;
        input.feature.schedule(passes, views, input.opaque)
    }
    fn build(
        &self,
        _: &worldrunner_render_post::BuildContext<'_>,
    ) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(WaterPrepared(self.state.clone())))
    }
}
struct WaterPrepared(std::sync::Arc<parking_lot::RwLock<WaterState>>);
const _: () = worldrunner_render_post::assert_send_sync::<WaterPrepared>();
impl PreparedFeature for WaterPrepared {
    fn prepare(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), FrameError> {
        self.0
            .write()
            .input
            .as_mut()
            .expect("validated water input")
            .feature
            .prepare(context)
    }
    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        self.0
            .write()
            .input
            .as_mut()
            .expect("validated water input")
            .feature
            .commit(context);
    }
    fn finish_draws(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        drawn: worldrunner_render_post::DrawRecords,
    ) {
        self.0
            .write()
            .input
            .as_mut()
            .expect("validated water input")
            .feature
            .finish_draws(context, drawn);
    }
    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        self.0
            .read()
            .input
            .as_ref()
            .expect("validated water input")
            .feature
            .draw(context, pass)
    }
}

/// Validates the bounded stock water model before allocating GPU resources.
pub fn validate_settings(settings: &SceneWaterBody) -> Result<(), FrameError> {
    if settings.roughness_micro > 1_000_000 {
        return Err(FrameError::WaterSettings("roughness must be 0..=1000000"));
    }
    if settings.color_micro.iter().any(|value| *value > 1_000_000)
        || settings
            .absorption_micro
            .iter()
            .any(|value| *value > 10_000_000)
    {
        return Err(FrameError::WaterSettings(
            "colour or absorption exceeds the stock range",
        ));
    }
    if settings.validate().is_err() {
        return Err(FrameError::WaterSettings("invalid rectangle"));
    }
    Ok(())
}

/// Beer transmittance for a nonnegative distance through the medium, in metres.
pub fn transmittance(absorption_per_meter: f32, distance_meters: f32) -> f32 {
    (-absorption_per_meter * distance_meters.max(0.0)).exp()
}

/// The snapshot banks of water. The stock passes read both depths of the water they draw; a
/// game-drawn water reads neither, so it holds none.
fn snapshot_banks(
    device: &wgpu::Device,
    config: worldrunner_render_post::FrameConfig,
    stock: bool,
) -> [Snapshots; 3] {
    std::array::from_fn(|_| Snapshots::with_depths(device, config, stock, stock))
}

#[derive(Clone, Debug)]
pub(crate) struct Water {
    pub draw_count: crate::draw::pass_statistics::PassCounter,
    pub settings: std::sync::Arc<[SceneWaterBody]>,
    pub snapshots: [Snapshots; 3],
    samples: u32,
    depth: DepthMode,
    pub(crate) stock: Option<StockWater>,
    authority: worldrunner_render_gpu::submission::SubmissionAuthority,
    pub environment: [wgpu::TextureView; 2],
    pub environment_intensity_micro: u32,
    pub surface_inputs: Vec<[Option<wgpu::TextureView>; 3]>,
}

#[derive(Clone, Debug)]
pub(crate) struct StockWater {
    pub(crate) bodies: std::sync::Arc<[Body]>,
    pub(crate) programs: std::sync::Arc<parking_lot::RwLock<program::Programs>>,
    pub(crate) receivers: [[wgpu::Texture; 3]; 3],
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) surface_samplers: Vec<wgpu::Sampler>,
}
impl Water {
    /// The stock receivers of each frame slot. Only water the stock passes draw keeps them, so
    /// this is read only by the stock passes.
    pub fn receivers(&self) -> &[[wgpu::Texture; 3]; 3] {
        &self
            .stock
            .as_ref()
            .expect("the stock passes read the receivers of water they draw")
            .receivers
    }

    pub fn resized(
        &self,
        device: &wgpu::Device,
        config: worldrunner_render_post::FrameConfig,
    ) -> Result<Self, FrameError> {
        let stock = self.stock.is_some();
        let mut replacement = Self::new(
            device,
            &self.authority,
            config,
            self.settings.to_vec(),
            stock,
        )?;
        if let (Some(next), Some(current)) = (&mut replacement.stock, &self.stock) {
            next.programs = current.programs.clone();
        }
        replacement.environment.clone_from(&self.environment);
        replacement.environment_intensity_micro = self.environment_intensity_micro;
        replacement.surface_inputs.clone_from(&self.surface_inputs);
        Ok(replacement)
    }
    /// Water whose stock passes draw it when `stock` is set. Otherwise the game draws it, and no
    /// receivers or depth snapshot are created for it.
    pub fn new(
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        config: worldrunner_render_post::FrameConfig,
        settings: Vec<SceneWaterBody>,
        stock: bool,
    ) -> Result<Self, FrameError> {
        if config.format != wgpu::TextureFormat::Rgba16Float
            || !matches!(config.samples, 1 | 2 | 4 | 8)
        {
            return Err(FrameError::WaterSettings(
                "water requires HDR at 1, 2, 4 or 8 samples",
            ));
        }
        let geometry = settings
            .iter()
            .map(geometry::vertices)
            .collect::<Result<Vec<_>, _>>()?;
        if geometry.iter().any(|vertices| {
            u64::try_from(vertices.len()).expect("bounded geometry") * 12
                > device.limits().max_buffer_size
        }) {
            return Err(FrameError::WaterSettings(
                "water geometry exceeds device buffer limit",
            ));
        }
        let settings: std::sync::Arc<[SceneWaterBody]> = settings.into();
        let stock_resources = stock.then(|| {
            let bodies = geometry
                .into_iter()
                .zip(settings.iter())
                .map(|(vertices, settings)| {
                    Body::new(
                        device,
                        &vertices,
                        endpoint::coordinates(settings).as_deref(),
                    )
                })
                .collect::<Vec<_>>()
                .into();
            StockWater {
                bodies,
                receivers: receivers::slots(device, config),
                programs: std::sync::Arc::new(parking_lot::RwLock::new(program::Programs::new(
                    device, authority,
                ))),
                sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                }),
                surface_samplers: surface::samplers(device, &settings),
            }
        });
        Ok(Self {
            draw_count: crate::draw::pass_statistics::PassCounter::default(),
            authority: authority.clone(),
            environment: receivers::empty_environment(device),
            environment_intensity_micro: 1_000_000,
            surface_inputs: vec![[None, None, None]; settings.len()],
            settings,
            snapshots: snapshot_banks(device, config, stock),
            stock: stock_resources,
            samples: config.samples,
            depth: DepthMode::Independent,
        })
    }
    /// The feature of frame slot `timing.1`, its body draws prepared for passes with `depth`
    /// and retained by `encoder`'s frame.
    ///
    /// # Errors
    /// Fails when a body's program cannot be built or its draw prepared, and with
    /// `ForeignAuthority` when `encoder` is a frame of another authority than the one water was
    /// installed with.
    pub fn feature(
        &self,
        encoder: &wgpu::CommandEncoder,
        frame: &FrameUniform,
        time: f32,
        slot: usize,
        shadow: Option<&wgpu::BindGroup>,
        depth: DepthMode,
    ) -> Result<WaterFeature, worldrunner_render_program::error::ProgramError> {
        let snapshots = &self.snapshots[slot];
        let mut water = self.clone();
        water.depth = depth;
        let base = frame.specular_convention.shader_options();
        let options = [
            base[0],
            base[1],
            base[2],
            base[3],
            terms::mask(&self.settings),
        ];
        let draws = water.body_draws(options, shadow.is_some(), slot, encoder)?;
        Ok(WaterFeature {
            water,
            snapshots: snapshots.clone(),
            frame: *frame,
            time,
            slot,
            draws,
            shadow: shadow.cloned(),
        })
    }

    /// The prepared draw of each body with vertices, `None` for one without, for frame slot
    /// `slot`. A body draws with the frame's options and its own vertex seed key.
    fn body_draws(
        &self,
        options: [u32; 5],
        shadows: bool,
        slot: usize,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<
        Vec<Option<worldrunner_render_program::runtime::PreparedProgramDraw>>,
        worldrunner_render_program::error::ProgramError,
    > {
        let stock = self.stock.as_ref().expect("stock water feature resources");
        let mut programs = stock.programs.write();
        let snapshots = &self.snapshots[slot];
        let owner: worldrunner_render_program::runtime::Keepalive =
            std::sync::Arc::new(stock.bodies.clone());
        stock
            .bodies
            .iter()
            .zip(self.settings.iter())
            .enumerate()
            .map(|(index, (body, settings))| {
                if body.vertices == 0 {
                    return Ok(None);
                }
                let mut key = options;
                key[4] |= vertex_seeds::key(settings);
                let inputs = program::BodyInputs {
                    uniform: &body.uniforms[slot],
                    snapshot_color: &snapshots.color,
                    snapshot_depth: snapshots.depth(),
                    environment: &self.environment,
                    sampler: &stock.sampler,
                    surface: self.surface_inputs[index].each_ref().map(Option::as_ref),
                    surface_sampler: &stock.surface_samplers[index],
                    vertices: &body.buffer,
                    vertex_count: body.vertices,
                    seed: body.seed.as_ref(),
                };
                programs
                    .prepare(
                        (key, shadows),
                        self.depth,
                        self.samples,
                        &inputs,
                        &owner,
                        encoder,
                    )
                    .map(Some)
            })
            .collect()
    }
}
pub(crate) fn water_source(shadows: bool) -> String {
    let shadow_source = if shadows {
        format!(
            "{}\n{}",
            worldrunner_render_shadow::shadow_wgsl!(),
            include_str!("shader/shadows.wgsl").anchored(
                "water::water_source",
                3,
                "@group(2)",
                "@group(1)"
            )
        )
    } else {
        include_str!("shader/unshadowed.wgsl").to_owned()
    };
    format!(
        "{}\n{}\n{}\n{}\n{shadow_source}\n{}",
        worldrunner_render_lighting::lighting_wgsl!(),
        worldrunner_render_post::post_wgsl!(),
        include_str!("shader/lighting.wgsl").anchored(
            "water::water_source",
            1,
            "@binding(0)",
            "@binding(3)"
        ),
        include_str!("shader/camera_rays.wgsl"),
        concat!(
            include_str!("water/ambient_visibility.wgsl"),
            "\n",
            include_str!("water/optics.wgsl"),
            "\n",
            include_str!("water/water.wgsl"),
            "\n",
            include_str!("water/screen.wgsl"),
            "\n",
            include_str!("water/terms.wgsl"),
            "
",
            include_str!("water/shadow_lookup.wgsl"),
            "
",
            include_str!("water/shadow_response.wgsl"),
            "
",
            include_str!("water/shadow_visibility.wgsl")
        )
    )
}

pub(crate) struct WaterFeature {
    water: Water,
    snapshots: Snapshots,
    frame: FrameUniform,
    time: f32,
    slot: usize,
    /// Each body's draw, prepared and retained by the frame; `None` for a body without vertices.
    draws: Vec<Option<worldrunner_render_program::runtime::PreparedProgramDraw>>,
    shadow: Option<wgpu::BindGroup>,
}
impl WaterFeature {
    pub fn schedule(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
        opaque: PassEntry,
    ) -> Result<FeatureDeclaration, FrameError> {
        let config = worldrunner_render_post::FrameConfig::new(
            self.snapshots.size,
            wgpu::TextureFormat::Rgba16Float,
            self.snapshots.samples,
        );
        let source = passes
            .iter()
            .find(|pass| pass.entry() == opaque)
            .ok_or(FrameError::MissingPass(opaque))?;
        planning::snapshot_source(source, views, config, false)?;
        planning::snapshot_source(source, views, config, true)?;
        let mut declaration = FeatureDeclaration::new(PassSlot::TransparentWater);
        declaration.passes.clear();
        let mut water = source.clone();
        water.slot = PassSlot::TransparentWater;
        water.occurrence = 0;
        water.additional_colors.clear();
        water
            .color
            .as_mut()
            .ok_or(FrameError::AttachmentContract(opaque))?
            .load = AttachmentLoad::Load;
        let depth = water
            .depth
            .as_mut()
            .ok_or(FrameError::AttachmentContract(opaque))?;
        depth.load = AttachmentLoad::Load;
        // The surface writes depth even when relief card rejection made the Opaque copy read-only.
        depth.read_only = false;
        for view in receivers::views(&self.water.receivers()[self.slot])? {
            let mut attachment = crate::compositor::attachment(view.resource(), &view, false);
            attachment.load = AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT);
            water.additional_colors.push(attachment);
            views.push(view);
        }
        let additional_color_formats = water
            .additional_colors
            .iter()
            .map(|attachment| attachment.format)
            .collect();
        passes.push(water);
        let mut feature = FeatureDeclaration::new(PassSlot::TransparentWater)
            .passes
            .remove(0);
        feature.samples = self.snapshots.samples;
        feature.color_format = Some(wgpu::TextureFormat::Rgba16Float);
        feature.additional_color_formats = additional_color_formats;
        feature.depth_format = Some(self.water.depth.format());
        feature.reads = vec![
            ResourceRef::new("opaque snapshot color"),
            ResourceRef::new("opaque snapshot depth"),
        ];
        if self.shadow.is_some() {
            feature.reads.extend(
                views
                    .iter()
                    .map(AttachmentView::resource)
                    .filter(|resource| resource.name == "shadow depth"),
            );
        }
        declaration.passes.push(feature);
        declaration.effects.push("water");
        Ok(declaration)
    }
}
const _: () = worldrunner_render_post::assert_send_sync::<WaterFeature>();
impl PreparedFeature for WaterFeature {
    fn prepare(
        &mut self,
        _: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), FrameError> {
        Ok(())
    }
    fn finish_draws(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        drawn: worldrunner_render_post::DrawRecords,
    ) {
        let mut frame = context.publications();
        for (_, count) in drawn.into_typed::<crate::draw::DrawCount>() {
            self.water.draw_count.stage(&mut frame, count);
        }
    }
    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        let stock = self
            .water
            .stock
            .as_ref()
            .expect("stock water feature resources");
        for (s, body) in self.water.settings.iter().zip(stock.bodies.iter()) {
            let mut data = uniform_data(&self.frame, self.time, s);
            // The ambient vector has a spare lane for the independent cube scale.
            data[75] = number(i64::from(self.water.environment_intensity_micro)) / 1000.0;
            context.upload_buffer(&body.uniforms[self.slot], 768, &self.frame.to_bytes());
            context.upload_buffer(
                &body.uniforms[self.slot],
                0,
                &data
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
        }
    }
    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        match context.slot {
            PassSlot::TransparentWater => {
                let mut count = crate::draw::DrawCount::default();
                if let Some(shadow) = &self.shadow {
                    pass.set_bind_group(1, shadow, &[]);
                }
                for draw in self.draws.iter().flatten() {
                    worldrunner_render_program::record::ProgramPass::new(pass)
                        .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
                    count.draw(1);
                }
                worldrunner_render_post::DrawRecord::new(count)
            }
            _ => unreachable!("declared water slot"),
        }
    }
}
fn number(value: i64) -> f32 {
    // Decimal parsing avoids an unchecked integer narrowing at the scene boundary.
    value
        .to_string()
        .parse::<f32>()
        .expect("integer is a finite float")
        / 1000.0
}

fn uniform_data(frame: &FrameUniform, time: f32, s: &SceneWaterBody) -> Vec<f32> {
    let mut data = Vec::new();
    for matrix in [
        frame.view_projection,
        frame.view,
        frame.view_projection.inverse(),
    ] {
        data.extend(matrix.to_cols_array());
    }
    data.extend([
        number(s.east_min_millimeters),
        number(s.north_min_millimeters),
        number(s.height_millimeters),
        time,
    ]);
    data.extend([
        number(i64::try_from(s.east_extent_millimeters).expect("validated extent")),
        number(i64::try_from(s.north_extent_millimeters).expect("validated extent")),
        number(i64::from(s.flow_millimeters_per_second[0])),
        number(i64::from(s.flow_millimeters_per_second[1])),
    ]);
    data.extend(
        s.color_micro
            .map(|v| crate::view::meters_scalar(v) / 1000.0),
    );
    data.push(crate::view::meters_scalar(s.roughness_micro) / 1000.0);
    data.extend(
        s.absorption_micro
            .map(|v| crate::view::meters_scalar(v) / 1000.0),
    );
    data.push(number(i64::from(
        s.material.flow_period_milliseconds.unwrap_or(0),
    )));
    data.extend(frame.sun_direction.to_array());
    data.push(0.0);
    data.extend(frame.sun_irradiance.to_array());
    data.push(0.0);
    data.extend(frame.ambient_sky.to_array());
    data.push(0.0);
    data.extend([
        1.0 / number(i64::from(s.material.tile_millimeters[0])),
        1.0 / number(i64::from(s.material.tile_millimeters[1])),
        f32::from(u8::from(s.material.normal.is_some())),
        number(i64::from(s.material.flow_speed_millimeters_per_second))
            * f32::from(u8::from(s.material.flow.is_some())),
    ]);
    data.extend(optics::uniforms(s));
    data.extend(terms::uniforms(s, frame.animation_time_milliseconds));
    data
}
