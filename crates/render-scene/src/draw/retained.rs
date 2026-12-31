use super::decals;
use worldrunner_render_plan::{SceneObject, SceneTransform};

use super::{InstanceError, InstanceHandle, InstanceWrite, SceneGpu};
#[cfg(test)]
mod test_hooks;

impl SceneGpu {
    /// Replaces ordered decal metadata without touching unrelated resident resources.
    /// IDs break selection ties; input order is compositing order.
    pub fn set_decal_placements(
        &mut self,
        placements: Vec<(u64, worldrunner_render_plan::SceneDecal)>,
    ) -> Result<(), super::DrawError> {
        self.decals.replace(placements)
    }

    pub fn decal_placements(&self) -> Vec<(u64, worldrunner_render_plan::SceneDecal)> {
        self.decals.placements()
    }

    /// Replaces the validated post description without changing resident geometry.
    pub fn set_post_settings(
        &mut self,
        effects: &worldrunner_render_plan::SceneEffects,
    ) -> Result<(), worldrunner_render_post::PostError> {
        self.post = crate::post::settings(effects)?;
        Ok(())
    }

    /// Changes screen-space reflection parameters without rebuilding the resident scene.
    /// Enabling or disabling reflections changes the receiver pipelines, so it still needs a
    /// rebuild and is rejected here; nothing changes on error.
    ///
    /// # Errors
    ///
    /// Returns [`worldrunner_render_post::FrameError::SsrSettings`] for invalid settings or
    /// when the change turns reflections on or off.
    pub fn set_ssr_settings(
        &mut self,
        ssr: Option<worldrunner_render_plan::SceneSsr>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.validate_ssr_settings(ssr.as_ref())?;
        self.ssr = ssr;
        Ok(())
    }

    /// Checks whether the resident pipelines can accept the proposed reflection settings.
    pub fn validate_ssr_settings(
        &self,
        ssr: Option<&worldrunner_render_plan::SceneSsr>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if let Some(settings) = ssr {
            crate::ssr::validate_settings(settings)?;
        }
        if reflections_enabled(self.ssr.as_ref()) != reflections_enabled(ssr) {
            return Err(worldrunner_render_post::FrameError::SsrSettings(
                "enabling or disabling reflections changes pipelines; rebuild the resident",
            ));
        }
        Ok(())
    }

    pub(crate) fn caster_generation(&self) -> u64 {
        self.casters.generation
    }

    /// Provisions bounded page uploads and declares stock geometry's capture writes.
    pub fn capture_write_keys(
        &self,
        device: &wgpu::Device,
    ) -> Result<
        Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
        worldrunner_render_post::FrameError,
    > {
        let mut geometry_keys = Vec::new();
        if let Some(streaming) = self.terrain.as_ref().and_then(|t| t.streaming.as_ref()) {
            geometry_keys.push(crate::compositor::publication::key(&streaming.committed));
        }
        let mut keys = vec![
            crate::compositor::publication::key(&self.frame),
            crate::compositor::publication::key(
                &self.views[super::selection_reuse::CAMERA].published,
            ),
        ];
        keys.extend(geometry_keys);
        keys.extend(self.local_lights.write_keys());
        keys.extend(self.objects.group_write_keys());
        keys.extend(self.pass_counters.write_keys());
        keys.push(crate::compositor::publication::key(&self.effect_statistics));
        keys.push(crate::compositor::publication::key(
            &self.pass_counters.geometry,
        ));
        keys.extend(self.sky.as_ref().and_then(crate::sky::Sky::write_key));
        keys.extend(
            self.views[super::selection_reuse::CAMERA + 1..]
                .iter()
                .map(|view| crate::compositor::publication::key(&view.published)),
        );
        keys.extend(
            self.views
                .iter()
                .map(|view| crate::compositor::publication::key(&view.compaction.committed)),
        );
        keys.push(self.gather.write_key());
        keys.extend(
            self.instances
                .batches
                .values()
                .map(crate::instances::batch::InstanceBatch::publication_key),
        );
        if let Some(pages) = self.camera_pages() {
            let mut pages = pages.write();
            pages.prepare_capture(device)?;
            keys.extend(pages.capture_write_keys());
        }
        Ok(keys)
    }

    /// Select the admitted slot before encoding. The host must retain its admission
    /// until submission completion before selecting the same slot again.
    pub fn select_frame_slot(&mut self, slot: usize) {
        self.decals.slot = slot;
        let (buffer, group) = &self.frame_slots[slot];
        if let Some(pages) = self.terrain.as_ref().and_then(super::GpuTerrain::pages) {
            pages.write().frame_slot = slot;
        }
        self.frame_buffer = buffer.clone();
        self.frame_group = group.group.clone();
    }

    fn validate_relief_placement(&self, object: SceneObject) -> Result<(), InstanceError> {
        let (mesh, material) = (
            object.mesh().raw() as usize,
            object.material().raw() as usize,
        );
        object.transform().validate()?;
        if let Some(selection) = self.mesh_selection.get(mesh)
            && material < self.instances.pipelines.len()
        {
            super::descriptors::validate_relief(object, || {
                selection.has_relief(&self.instances.pipelines, material)
            })?;
        }
        Ok(())
    }

    fn validate_records_placement(&self, object: SceneObject) -> Result<(), InstanceError> {
        let mesh = object.mesh().raw() as usize;
        let Some(programs) = &self.declared_programs else {
            return Ok(());
        };
        for (&(format, _choice), program) in programs.iter() {
            if program.streams.groups_only()
                && self.meshes.get(mesh).is_some_and(|mesh| {
                    mesh.lods
                        .iter()
                        .any(|lod| lod.declared.is_some_and(|draw| draw.format == format))
                })
            {
                return Err(InstanceError::RecordsPlacement { mesh, format });
            }
        }
        Ok(())
    }

    /// Adds a placement referencing this scene's existing mesh/material tables.
    /// Queue writes are deferred until [`Self::flush_instances`].
    pub fn add_instance(
        &mut self,
        object: SceneObject,
        visible: bool,
    ) -> Result<InstanceHandle, InstanceError> {
        self.validate_relief_placement(object)?;
        self.validate_records_placement(object)?;
        let handle = self.instances.add(object, visible)?;
        self.adjust_blend_placement(object, true);
        let added = self.caster_bounds(handle);
        self.record_caster_change(None, added);
        Ok(handle)
    }

    /// Enumerates live handles in slot order, initially the input object order.
    /// Removed slots are reused lowest-first, with a new generation.
    pub fn instance_handles(&self) -> impl Iterator<Item = InstanceHandle> + '_ {
        self.instances.handles()
    }

    /// Reads the current CPU placement and visibility, including pending edits.
    pub fn instance(&self, handle: InstanceHandle) -> Result<(SceneObject, bool), InstanceError> {
        self.instances.get(handle)
    }

    /// Removes a placement without moving surviving batch slots or rewriting bytes.
    pub fn remove_instance(&mut self, handle: InstanceHandle) -> Result<(), InstanceError> {
        let object = self.instances.get(handle)?.0;
        let removed = self.caster_bounds(handle);
        self.instances.remove(handle)?;
        self.adjust_blend_placement(object, false);
        self.record_caster_change(removed, None);
        Ok(())
    }

    /// Replaces a validated transform. Repeated edits coalesce at frame flush.
    pub fn set_instance_transform(
        &mut self,
        handle: InstanceHandle,
        transform: SceneTransform,
    ) -> Result<(), InstanceError> {
        let object = self.instances.get(handle)?.0;
        self.validate_relief_placement(object.with_transform(transform))?;
        let old = *object.transform();
        let before = self.caster_bounds(handle);
        self.instances.set_transform(handle, transform)?;
        if old != transform {
            let after = self.caster_bounds(handle);
            self.record_caster_change(before, after);
        }
        Ok(())
    }

    /// Replaces all placement fields while preserving visibility and handle identity.
    /// Mesh and material must be unchanged. Edits coalesce through the sparse flush.
    pub fn set_instance_object(
        &mut self,
        handle: InstanceHandle,
        object: SceneObject,
    ) -> Result<(), InstanceError> {
        let old = self.instances.get(handle)?.0;
        self.validate_relief_placement(object)?;
        let before = self.caster_bounds(handle);
        self.instances.set_object(handle, object)?;
        if old.lod_distance_scale_millionths() != object.lod_distance_scale_millionths() {
            self.casters.global();
        } else if old != object {
            let after = self.caster_bounds(handle);
            self.record_caster_change(before, after);
        }
        Ok(())
    }

    /// Changes draw membership without a GPU write, including shadow membership.
    pub fn set_instance_visible(
        &mut self,
        handle: InstanceHandle,
        visible: bool,
    ) -> Result<(), InstanceError> {
        let before = self.caster_bounds(handle);
        let changed = self.instances.get(handle)?.1 != visible;
        self.instances.set_visible(handle, visible)?;
        if changed {
            let after = self.caster_bounds(handle);
            self.record_caster_change(before, after);
        }
        Ok(())
    }

    /// Writes only changed contiguous instance ranges before recording a frame.
    /// Returns sparse edit ranges independently of any required recovery uploads.
    /// Cancelled replacement buffers are fully initialized before later draws.
    /// Use the same device and queue as upload. Drawing with pending bytes panics.
    pub fn flush_instances(
        &mut self,
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    ) -> Result<Vec<InstanceWrite>, super::DrawError> {
        use worldrunner_render_gpu::submission::SubmitError;
        let mut writes = Vec::new();
        let prepared = authority
            .prepare(device, |encoder, _| {
                let mut context = worldrunner_render_post::PrepareContext::new(device, encoder)
                    .map_err(SubmitError::from)?;
                writes = self.prepare_instances(&mut context)?;
                context.finish();
                Ok::<_, super::DrawError>(())
            })
            .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
        prepared.submit()?;
        Ok(writes)
    }
}

impl SceneGpu {
    /// Encodes growth copies followed by changed ranges before this frame's draws.
    /// Requires the active transaction encoder; cancellation discards publication.
    /// When the census refuses a batch, the uploads of the batches before it stay encoded and
    /// the refused batch keeps its buffers and its pending edits.
    pub fn flush_instances_encoded(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<Vec<InstanceWrite>, worldrunner_render_post::FrameError> {
        let mut context = worldrunner_render_post::PrepareContext::new(device, encoder)?;
        let writes = self.prepare_instances(&mut context);
        // The batches flushed before a refusal have staged their publication already, so their
        // copies must be encoded even when this returns the refusal.
        context.finish();
        Ok(writes?)
    }

    /// Discards per-instance motion, for the first frame after a camera cut.
    /// The next visible frame initializes previous transforms from the current placements.
    /// Upload-only submissions and abandoned colour draws leave the reset pending.
    pub fn reset_velocity_history(&mut self) {
        for batch in self.instances.batches.values_mut() {
            batch.reset_velocity_history();
        }
    }

    /// Keeps previous-frame instance transforms while the pass draws velocity pipelines.
    pub(crate) fn track_previous_transforms(&mut self, track: bool) {
        self.instances.track_previous = track;
    }

    /// Stages sparse edits in batch order. On refusal, earlier batches may already have
    /// staged uploads. [`Self::flush_instances_encoded`] records them before returning the error.
    ///
    /// # Errors
    /// [`MemoryRefusal`](worldrunner_render_gpu::census::MemoryRefusal) when a batch must grow and
    /// the census refuses its buffers. That batch keeps its buffers and its pending edits.
    pub fn prepare_instances(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<Vec<InstanceWrite>, worldrunner_render_gpu::census::MemoryRefusal> {
        let mut candidates = self.instance_history.write();
        candidates.clear();
        self.instances.flush_all(context, &mut candidates)
    }

    pub(crate) fn prepare_borrowed_instances(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), worldrunner_render_gpu::census::MemoryRefusal> {
        self.instances.prepare_borrowed(context)
    }

    /// Commit both growth and fitting edits before compaction reads the instance buffers.
    pub(crate) fn commit_borrowed_instances(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) {
        let mut candidates = self.instance_history.write();
        candidates.clear();
        self.instances.commit_borrowed(context, &mut candidates);
    }
}

impl SceneGpu {
    /// The write key for publishing the last submitted colour draw's instance state.
    /// Include it in the colour suffix's capture contract. Capture prefixes and resource
    /// uploads never own this key; [`Self::capture_write_keys`] lists their geometry writes.
    pub fn instance_history_key(&self) -> worldrunner_render_gpu::submission::capture::WriteKey {
        crate::compositor::publication::key(&self.instance_history)
    }

    pub(super) fn publish_instance_history(
        &self,
        context: &worldrunner_render_post::PrepareContext<'_>,
    ) {
        // Capture records a write violation and refuses the prepared frame before enqueue.
        let _ = self.stage_instance_history(&context.publications());
    }

    pub(super) fn stage_instance_history(
        &self,
        owner: &worldrunner_render_gpu::submission::Publications,
    ) -> Result<(), worldrunner_render_gpu::submission::capture::WriteError> {
        let candidates = self.instance_history.read().clone();
        if candidates.is_empty() {
            return Ok(());
        }
        owner
            .clone()
            .stage_write(self.instance_history_key(), move || {
                for candidate in candidates {
                    candidate.publish();
                }
            })
    }

    /// Publishes CPU selection state and stages its matching encoder-ordered uniform.
    /// Call only within the scheduler's infallible commit phase.
    pub fn commit_frame(
        &self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        frame: crate::frame::FrameUniform,
    ) {
        let published = self.frame.clone();
        let committed_group = self.committed_frame_group.clone();
        let slot = self.decals.slot;
        let bytes = self.decals.prepare(&frame, &self.frame_buffer);
        let group = self.decals.binding();
        *self.drawing_frame.write() = Some((context.publications(), frame, group.clone()));
        let counts = self.decal_counts.clone();
        let count = [super::decals::selected_count(&bytes), self.decals.count()];
        crate::compositor::publication::stage(context, &published.clone(), move || {
            published.store(Some(frame));
            counts.store(count);
            *committed_group.write() = group;
        });
        self.record_light_upload(slot);
        self.local_lights
            .stage(context, slot, self.decals.light_buffer());
        self.objects
            .stage_declared_inputs(context, self.has_frame_source());
        context.upload_buffer(&self.frame_buffer, 0, &frame.to_bytes());
        context.upload_buffer(
            self.decals.previous_buffer(),
            0,
            &frame.previous_frame_bytes(),
        );
        context.upload_buffer(&self.decals.buffers[self.decals.slot], 0, &bytes);
    }
}

impl SceneGpu {
    /// Whether the draw in progress belongs to the transaction that committed the frame.
    pub(super) fn drawing_in_transaction(&self) -> bool {
        self.drawing_frame
            .read()
            .as_ref()
            .is_some_and(|(owner, _, _)| {
                worldrunner_render_gpu::submission::Publications::current()
                    .is_some_and(|current| current.same_transaction(owner))
            })
    }

    fn with_frame_binding<T>(&self, read: impl FnOnce(&decals::FrameBinding) -> T) -> T {
        if self.drawing_in_transaction() {
            read(
                &self
                    .drawing_frame
                    .read()
                    .as_ref()
                    .expect("prepared frame")
                    .2,
            )
        } else {
            read(&self.committed_frame_group.read())
        }
    }

    pub(super) fn drawing_frame_binding(&self) -> decals::FrameBinding {
        self.with_frame_binding(Clone::clone)
    }

    pub(super) fn drawing_frame_group(&self) -> wgpu::BindGroup {
        self.with_frame_binding(|binding| binding.group.clone())
    }

    /// The slot whose frame buffer the dynamic quads bind.
    pub(super) fn drawing_frame_slot(&self) -> usize {
        self.with_frame_binding(|binding| binding.slot)
    }
}

impl SceneGpu {
    /// Prepare atmospheric columns in the same cancellable frame transaction.
    pub(crate) fn prepare_sky(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &crate::frame::FrameUniform,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if let Some(sky) = &self.sky {
            sky.prepare(device, encoder, frame).map_err(|error| {
                worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "physical atmosphere",
                    reason: error.to_string(),
                }
            })?;
        }
        Ok(())
    }
}

/// Whether `ssr` draws reflections, the only SSR property the resident pipelines depend on.
#[must_use]
pub fn reflections_enabled(ssr: Option<&worldrunner_render_plan::SceneSsr>) -> bool {
    ssr.is_some_and(|settings| settings.enabled)
}
