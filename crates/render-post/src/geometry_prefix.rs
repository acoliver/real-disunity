use crate::{AttachmentView, FrameError, FramePlan, PassDeclaration, PassEntry};
use worldrunner_render_gpu::submission::Publications;

pub(crate) struct GeometryPrefix {
    frame: Publications,
    passes: Vec<PassDeclaration>,
    views: Vec<AttachmentView>,
}

/// One physical subresource the completed geometry prefix wrote in this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrefixCell {
    pub(crate) texture: wgpu::Texture,
    pub(crate) mip: u32,
    pub(crate) layer: u32,
}

/// What a geometry prefix already did for the frame that completes it.
#[derive(Default)]
pub(crate) struct CompletedPrefix {
    /// The listed entries the prefix recorded.
    pub(crate) entries: Vec<PassEntry>,
    /// Resources whose prepared writes the prefix staged into matching textures.
    pub(crate) prepared: Vec<crate::ResourceRef>,
    /// Physical subresources written by the prefix through prepared commands, pass attachments,
    /// or compute storage writes.
    pub(crate) written_cells: Vec<PrefixCell>,
}
impl GeometryPrefix {
    pub(crate) fn new(
        frame: Publications,
        passes: &[PassDeclaration],
        views: &[AttachmentView],
    ) -> Self {
        Self {
            frame,
            passes: passes.to_vec(),
            views: views.to_vec(),
        }
    }

    // A prepared write belongs to one physical mip and layer. Only the same name may
    // inherit it. A second name would let preparation stage the same write twice.
    fn inherited_writes(
        &self,
        views: &[AttachmentView],
    ) -> Result<Vec<crate::ResourceRef>, FrameError> {
        let mut prepared = Vec::new();
        for old in self.views.iter().filter(|view| view.prepared_contents()) {
            let resource = old.resource();
            if let Some(new) = views.iter().find(|view| {
                view.prepared_contents()
                    && view.texture() == old.texture()
                    && view.resource().mip == resource.mip
                    && view.resource().layer == resource.layer
            }) {
                if new.resource() != resource {
                    return Err(FrameError::AttachmentHazard(new.resource()));
                }
                prepared.push(resource);
            }
        }
        Ok(prepared)
    }

    fn written_cells(&self) -> Vec<PrefixCell> {
        let mut cells = Vec::new();
        let mut record = |view: &AttachmentView| {
            let cell = PrefixCell {
                texture: view.texture().clone(),
                mip: view.resource().mip,
                layer: view.resource().layer,
            };
            if !cells.contains(&cell) {
                cells.push(cell);
            }
        };
        for view in self.views.iter().filter(|view| view.prepared_contents()) {
            record(view);
        }
        for pass in &self.passes {
            for (resource, _) in pass.written() {
                if let Some(view) = self.views.iter().find(|view| view.resource() == resource) {
                    record(view);
                }
            }
        }
        cells
    }

    pub(crate) fn completed_entries(
        self,
        frame: &Publications,
        passes: &[PassDeclaration],
        views: &[AttachmentView],
    ) -> Result<CompletedPrefix, FrameError> {
        if !self.frame.same_frame(frame) {
            return Ok(CompletedPrefix::default());
        }
        let prepared = self.inherited_writes(views)?;
        let written_cells = self.written_cells();
        let mut entries = Vec::new();
        for produced in self.passes {
            // A depth-only consumer need not include metadata in its suffix plan.
            let Some(pass) = passes.iter().find(|pass| pass.entry() == produced.entry()) else {
                continue;
            };
            if pass.color != produced.color
                || pass.additional_colors != produced.additional_colors
                || pass.depth != produced.depth
            {
                return Err(FrameError::AttachmentContract(pass.entry()));
            }
            for attachment in pass
                .color
                .iter()
                .chain(&pass.additional_colors)
                .chain(&pass.depth)
            {
                let old = self
                    .views
                    .iter()
                    .find(|view| view.resource() == attachment.resource);
                let new = views
                    .iter()
                    .find(|view| view.resource() == attachment.resource);
                if !matches!((old, new), (Some(old), Some(new)) if old.texture() == new.texture()) {
                    return Err(FrameError::AttachmentView(attachment.resource));
                }
            }
            entries.push(pass.entry());
        }
        Ok(CompletedPrefix {
            entries,
            prepared,
            written_cells,
        })
    }
}

impl<F: super::StageFactory> super::PostChain<F> {
    pub(super) fn completed_geometry_prefix(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        passes: &[PassDeclaration],
        views: &[AttachmentView],
    ) -> Result<CompletedPrefix, FrameError> {
        let frame = Publications::for_encoder(encoder)?;
        self.geometry_prefix
            .take()
            .map(|prefix| prefix.completed_entries(&frame, passes, views))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// The passes and views of the geometry prefix encoded in `encoder`'s frame, which the frame
    /// completing it may list again, or `None` when no prefix of that frame is pending.
    ///
    /// # Errors
    /// [`FrameError`] when `encoder` is not a checked transaction encoder.
    pub fn geometry_prefix_plan(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<Option<FramePlan<'_>>, FrameError> {
        let frame = Publications::for_encoder(encoder)?;
        Ok(self
            .geometry_prefix
            .as_ref()
            .filter(|prefix| prefix.frame.same_frame(&frame))
            .map(|prefix| FramePlan {
                entries: crate::FrameEntries::Declared(&prefix.passes),
                views: &prefix.views,
                requested: &[],
            }))
    }
}

/// The retained features a geometry prefix does not run, and where each one sat.
pub(super) struct Parked {
    /// The parked features with their registration indices, in ascending order.
    features: Vec<(usize, crate::frame::RegisteredFeature)>,
}

impl<F: super::StageFactory> super::PostChain<F> {
    /// Registers a feature that takes part in geometry prefixes as well as in the frames that
    /// complete them.
    ///
    /// Such a feature draws only in entries a prefix completes, such as the game's passes after
    /// the depth prepass. Its `plan` is called for each frame as for any retained feature, and
    /// for each geometry prefix through [`Self::plan_prefix_features`]; the prefix prepares and
    /// draws it. A frame that completes the prefix neither prepares nor draws it again when the
    /// prefix completed every entry it declares, and runs it as usual otherwise. A participant
    /// that plans no pass into a prefix takes no part in that prefix: the prefix neither prepares
    /// nor draws it, and the frame prepares, commits and finishes it as an ordinary feature, as a
    /// frame drawn whole does whenever it plans no pass.
    ///
    /// # Errors
    /// As [`Self::register`].
    pub fn register_prefix(
        &mut self,
        device: &wgpu::Device,
        feature: Box<dyn crate::FrameFeature>,
    ) -> Result<crate::FeatureId, FrameError> {
        let id = self.register(device, feature)?;
        self.features[id.0].prefix = true;
        Ok(id)
    }

    /// Whether any registered feature takes part in geometry prefixes.
    pub fn has_prefix_features(&self) -> bool {
        self.features.iter().any(|feature| feature.prefix)
    }

    /// Plans the prefix participants into the pass list of the next geometry prefix, after the
    /// prefix's own passes, and keeps the declarations of those that planned a pass for
    /// [`Self::encode_geometry_prefix`]. The caller orders the list, and discards the plan with
    /// [`Self::discard_prefix_plan`] when it cannot. For each participant that declares no
    /// passes, the chain removes its appended passes and views and restores prepared marks
    /// before planning the next participant.
    ///
    /// # Errors
    /// The first participant's planning error, which keeps no plan and rolls back its pass and
    /// view changes.
    pub fn plan_prefix_features(
        &mut self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<(), FrameError> {
        self.planned_prefix = None;
        let mut views = crate::PlanningViews::new(views);
        let mut planned = Vec::new();
        for (index, feature) in self.features.iter().enumerate() {
            if feature.prefix {
                let checkpoint = views.checkpoint();
                let pass_checkpoint = passes.len();
                let declaration = match feature.source.plan(passes, &mut views) {
                    Ok(declaration) => declaration,
                    Err(error) => {
                        views.rollback(checkpoint);
                        passes.truncate(pass_checkpoint);
                        return Err(error);
                    }
                };
                if declaration.passes.is_empty() {
                    views.rollback(checkpoint);
                    passes.truncate(pass_checkpoint);
                } else {
                    planned.push((index, declaration));
                }
            }
        }
        self.planned_prefix = Some(planned);
        Ok(())
    }

    /// Whether [`Self::plan_prefix_features`] planned participants that no geometry prefix has
    /// encoded yet.
    pub fn has_prefix_plan(&self) -> bool {
        self.planned_prefix.is_some()
    }

    /// Drops the declarations [`Self::plan_prefix_features`] kept, for a prefix that will not be
    /// encoded, so no later prefix encodes with them.
    pub fn discard_prefix_plan(&mut self) {
        self.planned_prefix = None;
    }

    /// Takes out every retained feature but the prefix participants planned for this prefix,
    /// which keep the declarations they were planned with.
    pub(super) fn park_non_prefix_features(&mut self) -> Parked {
        let planned = self.planned_prefix.take().unwrap_or_default();
        let mut kept = Vec::new();
        let mut features = Vec::new();
        for (index, mut feature) in std::mem::take(&mut self.features).into_iter().enumerate() {
            if let Some((_, declaration)) = planned.iter().find(|(planned, _)| *planned == index) {
                feature.declaration = declaration.clone();
                kept.push(feature);
            } else {
                features.push((index, feature));
            }
        }
        self.features = kept;
        Parked { features }
    }

    pub(super) fn restore_parked_features(&mut self, parked: Parked) {
        // Ascending, so every feature registered before `index` is already back in place.
        for (index, feature) in parked.features {
            self.features.insert(index, feature);
        }
    }

    /// The retained features a frame prepares and draws: every one but the prefix participants
    /// whose entries a geometry prefix of the same frame completed.
    pub(super) fn active_features<'a>(
        &'a mut self,
        completed: &'a [PassEntry],
    ) -> impl Iterator<Item = &'a mut crate::frame::RegisteredFeature> {
        self.features
            .iter_mut()
            .filter(move |feature| !feature.completed_in(completed))
    }
}
