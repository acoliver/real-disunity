#[cfg(test)]
mod test_hooks;
#[cfg(test)]
#[path = "dynamic_tests.rs"]
mod tests;

use super::{Device, DrawError, PreparedScene, RenderScene, SceneGpu, ScenePipelines};

fn scene_dynamic_bindings<'a>(
    placeholder: &'a worldrunner_render_gpu::census::Tracked<wgpu::Texture>,
    sampler: &'a wgpu::Sampler,
    pipelines: &'a ScenePipelines,
    frame_slots: &[(
        worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        crate::draw::decals::EmptyGroup,
    )],
    runtime: &'a mut crate::dynamic::UnlitRuntime,
    authority: &'a worldrunner_render_gpu::submission::SubmissionAuthority,
) -> crate::dynamic::DynamicBindings<'a> {
    crate::dynamic::DynamicBindings {
        placeholder,
        sampler,
        target: crate::dynamic::QuadTarget::Scene(crate::dynamic::SceneStaging {
            pipelines,
            frames: frame_slots.iter().map(|(frame, _)| frame.clone()).collect(),
            runtime,
            authority,
        }),
    }
}

fn dynamic_refused(error: &crate::dynamic::DynamicError) -> worldrunner_render_post::FrameError {
    worldrunner_render_post::FrameError::FeaturePreparation {
        feature: "dynamic quads",
        reason: error.to_string(),
    }
}

impl SceneGpu {
    /// An empty resident scene for runtime contributions.
    pub fn empty(
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        pipelines: &ScenePipelines,
    ) -> Result<Self, DrawError> {
        let scene = RenderScene::new(worldrunner_render_plan::SceneParts {
            resources: worldrunner_render_plan::SceneResources::new(vec![], vec![])
                .expect("empty resources"),
            geometry: worldrunner_render_plan::SceneGeometry::new(vec![], vec![])
                .expect("empty geometry"),
            terrain: None,
            effects: None,
        })
        .expect("empty scene");
        Self::upload(
            device,
            authority,
            PreparedScene::new(&scene)?,
            pipelines,
            None,
        )
    }
    /// Atomically replaces the runtime quad contribution. The quads are prepared for the pass
    /// `pipelines` describe, which is the pass the frames that draw them must open.
    pub fn set_dynamic_quads(
        &mut self,
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        pipelines: &ScenePipelines,
        quads: &[crate::dynamic::DynamicQuad],
    ) -> Result<(), crate::dynamic::DynamicError> {
        validate_scene_quads(quads)?;
        self.dynamic.set_quads(
            device,
            authority,
            scene_dynamic_bindings(
                &self.retained.placeholder,
                &self.retained.sampler,
                pipelines,
                &self.frame_slots,
                &mut self.unlit,
                authority,
            ),
            quads,
        )
    }

    /// Atomically replaces the texture table and geometry of one native frame.
    pub fn set_dynamic_contribution(
        &mut self,
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        pipelines: &ScenePipelines,
        textures: &[worldrunner_render_plan::SceneTexture],
        quads: &[crate::dynamic::DynamicQuad],
    ) -> Result<(), crate::dynamic::DynamicError> {
        validate_scene_quads(quads)?;
        let mut staged = crate::dynamic::DynamicGpu::default();
        staged.set_textures(device, authority, textures)?;
        staged.set_quads(
            device,
            authority,
            scene_dynamic_bindings(
                &self.retained.placeholder,
                &self.retained.sampler,
                pipelines,
                &self.frame_slots,
                &mut self.unlit,
                authority,
            ),
            quads,
        )?;
        self.dynamic = staged;
        Ok(())
    }

    /// Makes the frame hold resident declared-group buffers through GPU completion.
    pub(crate) fn retain_declared_groups(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.objects
            .retain_declared_groups(encoder)
            .map_err(
                |error| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "declared instance groups",
                    reason: error.to_string(),
                },
            )
    }

    /// Prepares resident quads and leases dynamic contributions before opening their pass.
    pub(crate) fn prepare_dynamic(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        pipelines: &ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.dynamic
            .prepare_for(&mut self.unlit, pipelines)
            .map_err(|error| dynamic_refused(&error))?;
        self.retain_dynamic(encoder, pipelines)?;
        self.retain_declared_groups(encoder)
    }

    /// Makes the frame `encoder` records hold the resident quads' draws for the pass `pipelines`
    /// describe, or refuses by name when they were staged for another pass.
    pub(crate) fn retain_dynamic(
        &self,
        encoder: &wgpu::CommandEncoder,
        pipelines: &ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.dynamic
            .retain(encoder, pipelines)
            .map_err(|error| dynamic_refused(&error))
    }

    /// Releases every runtime texture, draw buffer and retained quad index buffer on unload.
    pub fn clear_dynamic(&mut self) {
        self.dynamic = crate::dynamic::DynamicGpu::default();
    }

    /// Replaces runtime textures and clears runtime geometry on success.
    pub fn set_dynamic_textures(
        &mut self,
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        textures: &[worldrunner_render_plan::SceneTexture],
    ) -> Result<(), crate::dynamic::DynamicError> {
        self.dynamic.set_textures(device, authority, textures)
    }
}

fn validate_scene_quads(
    quads: &[crate::dynamic::DynamicQuad],
) -> Result<(), crate::dynamic::DynamicError> {
    if let Some(index) = quads.iter().position(|quad| quad.depth_test) {
        return Err(crate::dynamic::DynamicError::InvalidQuad {
            index,
            field: "annotation depth requires retained UI",
        });
    }
    if let Some(index) = quads.iter().position(|quad| quad.corner_colors.is_some()) {
        return Err(crate::dynamic::DynamicError::CornerColorsRequireRetainedUi { index });
    }
    if let Some(index) = quads.iter().position(|quad| quad.distance_field.is_some()) {
        return Err(crate::dynamic::DynamicError::InvalidQuad {
            index,
            field: "distance effects require retained UI",
        });
    }
    Ok(())
}
