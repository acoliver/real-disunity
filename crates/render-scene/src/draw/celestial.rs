#[cfg(test)]
mod test_hooks;
use super::{GpuMesh, ScenePipelines};
use worldrunner_render_plan::RenderScene;

pub(super) fn upload(
    device: &wgpu::Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    scene: &RenderScene,
    pipelines: &ScenePipelines,
    meshes: &[GpuMesh],
) -> Result<Option<crate::sky::meshes::Meshes>, super::DrawError> {
    let Some(settings) = scene.effects().and_then(|effects| effects.atmosphere()) else {
        return Ok(None);
    };
    if settings.meshes.is_empty() {
        return Ok(None);
    }
    let draws = settings
        .meshes
        .iter()
        .map(|settings| {
            let lod = &meshes[settings.mesh.raw() as usize].lods[0];
            let material = &scene.resources().materials()[settings.material.raw() as usize];
            let mut bytes =
                crate::geometry::pack_model_instance(crate::sky::meshes::model(*settings));
            crate::geometry::tint_instance(&mut bytes, settings.tint);
            let instance = authority.census().create_buffer_init(
                device,
                "celestial mesh pose",
                worldrunner_render_gpu::census::ResourceClass::Mesh,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("celestial mesh pose"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                },
            )?;
            Ok(crate::sky::meshes::MeshDraw {
                lighting: settings.lighting,
                anchored: settings.anchor_millimeters.is_some(),
                vertices: lod.vertices.buffer().clone(),
                indices: lod.indices.buffer().clone(),
                first_index: lod.indices.first(),
                base_vertex: lod.vertices.base_vertex(),
                count: lod.index_count,
                material_index: settings.material.raw() as usize,
                instance,
                key: crate::pipeline::PipelineKey::from_material(material),
            })
        })
        .collect::<Result<Vec<_>, super::DrawError>>()?;
    Ok(Some(crate::sky::meshes::Meshes::new(
        device,
        authority.census(),
        pipelines,
        draws,
        crate::sky::lighting::Composition {
            physical: settings.scattering.is_some_and(|s| s.compose_celestial),
            separate: settings.celestial_composition
                == worldrunner_render_plan::SceneCelestialComposition::SeparateSurface,
            object_exposure: settings.celestial_exposure_micro.is_some(),
        },
    )))
}

impl super::SceneGpu {
    pub(crate) fn capture_celestial_textures(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
    ) -> Result<Vec<wgpu::Texture>, worldrunner_render_gpu::census::MemoryRefusal> {
        let Some(meshes) = &self.celestial else {
            return Ok(Vec::new());
        };
        Ok(meshes.capture_textures(device, size)?.to_vec())
    }

    pub(crate) fn plan_celestial(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        passes: &mut Vec<worldrunner_render_post::PassDeclaration>,
        views: &mut Vec<worldrunner_render_post::AttachmentView>,
        declaration: &mut worldrunner_render_post::FeatureDeclaration,
    ) -> Result<(), worldrunner_render_gpu::census::MemoryRefusal> {
        self.celestial.as_ref().map_or(Ok(()), |meshes| {
            meshes.plan(device, size, passes, views, declaration)
        })
    }
    /// Holds the planned celestial target's count for the frame of `encoder`.
    ///
    /// # Errors
    /// Fails when `encoder` does not belong to the frame being prepared.
    pub(crate) fn hold_celestial(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.celestial
            .as_ref()
            .map_or(Ok(()), |meshes| meshes.hold_target(encoder))
            .map_err(
                |error| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "celestial meshes",
                    reason: error.to_string(),
                },
            )
    }
    /// Prepares the celestial bodies' pipelines for the frame `frame`, before the pass that
    /// draws them opens.
    ///
    /// # Errors
    /// Fails when the runtime refuses a body's program, material set or pipeline.
    pub(crate) fn prepare_celestial(
        &self,
        frame: &crate::frame::FrameUniform,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.celestial
            .as_ref()
            .map_or(Ok(()), |meshes| meshes.prepare(frame, &self.objects))
    }
    pub(crate) fn draw_celestial(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(meshes) = &self.celestial {
            meshes.draw_geometry(
                pass,
                &self.drawing_frame_group(),
                &self.drawing_uniform(),
                &self.objects,
            );
        }
    }
}
