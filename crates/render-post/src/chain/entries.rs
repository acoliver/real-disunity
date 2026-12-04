use super::PostChain;
use crate::StageFactory;

impl<F: StageFactory> PostChain<F> {
    /// Validates the complete frame before any feature prepares or draws.
    /// Borrowed resident features precede retained registrations in a slot.
    pub fn encode_geometry(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        borrowed: &mut [crate::BorrowedFeature<'_>],
    ) -> Result<(), crate::FrameError> {
        let declarations = self.declarations(borrowed);
        self.encode_entries(device, encoder, plan, borrowed, &declarations)
    }

    pub(super) fn encode_entries(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        borrowed: &mut [crate::BorrowedFeature<'_>],
        declarations: &[crate::FeatureDeclaration],
    ) -> Result<(), crate::FrameError> {
        let passes = plan.entries.declared();
        plan.entries.validate_identities()?;
        let native = match plan.entries {
            crate::FrameEntries::Declared(_) => {
                crate::frame::validate_plan(
                    &passes,
                    declarations,
                    plan.requested,
                    plan.views,
                    plan.operations,
                )?;
                None
            }
            crate::FrameEntries::Mixed { imports, .. } => {
                if !plan.operations.is_empty() {
                    return Err(crate::FrameError::UnsupportedEffect(
                        "external groups in a program schedule",
                    ));
                }
                crate::frame::validate_views(&passes, plan.views)?;
                Some(imports.registry)
            }
        };
        let completed = self.completed_geometry_prefix(encoder, plan)?;
        let mut local_registry = crate::contracts::ResourceRegistry::default();
        let registry = self
            .capture_resources
            .as_mut()
            .unwrap_or(&mut local_registry);
        if let Some(native) = native {
            registry.join(native)?;
        }
        let raster = crate::contracts::stock::compile_entries(
            device,
            plan.entries,
            plan.views,
            declarations,
            registry,
        )?;
        if native.is_some() {
            crate::frame::validate_products(
                &passes,
                declarations,
                plan.requested,
                plan.views,
                &[],
                &raster.native_outputs,
            )?;
            raster.preflight_programs(encoder)?;
        }
        let compute = self.prepare_features(
            device,
            encoder,
            borrowed,
            (plan, &raster, declarations),
            &completed,
        )?;
        self.record_entries(
            encoder,
            plan,
            (&passes, &raster, &compute),
            borrowed,
            &completed,
        )?;
        self.finish_feature_draws(device, encoder, borrowed, &completed)
    }

    fn record_entries(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        (passes, raster, compute): (
            &[crate::PassDeclaration],
            &crate::contracts::StockRaster,
            &crate::frame::ComputeStaging,
        ),
        borrowed: &[crate::BorrowedFeature<'_>],
        completed: &[crate::PassEntry],
    ) -> Result<(), crate::FrameError> {
        let timing = self.timing_state();
        let mut groups = crate::frame::OperationsSchedule::new(passes, plan.operations);
        for (index, work) in plan.entries.ordered().enumerate() {
            let entry = work.entry();
            if completed.contains(&entry) {
                continue;
            }
            groups.encode_before(index, &timing, encoder)?;
            let stamp = self.stamp(crate::PassId::Geometry(entry));
            let context = crate::DrawContext::new(entry);
            let crate::AuthoredEntry::Feature(declaration) = work else {
                raster.encode_program(index, &context, encoder, stamp.as_ref());
                continue;
            };
            if declaration.compute.is_some() {
                raster.encode_stock_compute(index, entry, encoder, stamp.as_ref(), |pass| {
                    compute.record(entry, pass)
                })?;
                continue;
            }
            #[cfg(feature = "test-support")]
            crate::entry_observation::record(crate::entry_observation::Recording::Entry(
                context.entry,
            ));
            #[cfg(feature = "test-support")]
            raster.encode_stock_pass(index, entry, encoder, stamp.as_ref(), |mut draw| {
                for feature in borrowed.iter().filter(|feature| {
                    feature
                        .declaration
                        .passes
                        .iter()
                        .any(|pass| pass.entry() == entry)
                }) {
                    feature.prepared.draw_stock(&context, draw.reborrow());
                }
                for feature in self.features.iter().filter(|feature| {
                    feature
                        .declaration
                        .passes
                        .iter()
                        .any(|pass| pass.entry() == entry)
                }) {
                    feature
                        .prepared
                        .as_ref()
                        .expect("validated feature build")
                        .draw(&context, draw.pass_mut());
                }
            })?;
            #[cfg(not(feature = "test-support"))]
            raster.encode_stock_pass(index, entry, encoder, stamp.as_ref(), |pass| {
                for feature in borrowed.iter().filter(|feature| {
                    feature
                        .declaration
                        .passes
                        .iter()
                        .any(|pass| pass.entry() == entry)
                }) {
                    feature.prepared.draw(&context, pass);
                }
                for feature in self.features.iter().filter(|feature| {
                    feature
                        .declaration
                        .passes
                        .iter()
                        .any(|pass| pass.entry() == entry)
                }) {
                    feature
                        .prepared
                        .as_ref()
                        .expect("validated feature build")
                        .draw(&context, pass);
                }
            })?;
        }
        groups.encode_rest(&timing, encoder)
    }

    fn finish_feature_draws(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        borrowed: &mut [crate::BorrowedFeature<'_>],
        completed: &[crate::PassEntry],
    ) -> Result<(), crate::FrameError> {
        let mut context = crate::PrepareContext::new(device, encoder)?;
        for feature in borrowed {
            feature.prepared.finish_draws(&mut context);
        }
        for feature in self.active_features(completed) {
            feature
                .prepared
                .as_mut()
                .expect("validated feature build")
                .finish_draws(&mut context);
        }
        self.upload_slots[self.frame_slot].extend(context.finish());
        Ok(())
    }
}
