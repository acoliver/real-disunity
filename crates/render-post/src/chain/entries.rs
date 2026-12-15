/// Compiles and records a checked native program segment into the caller's encoder.
pub fn encode_program_segment(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    segment: crate::ProgramSegment<'_>,
) -> Result<(), crate::FrameError> {
    let schedule = segment.schedule();
    let mut registry = crate::contracts::ResourceRegistry::default();
    if let crate::FrameEntries::Mixed { imports, .. } = schedule {
        registry.join(imports.registry)?;
    }
    let raster = crate::contracts::stock::compile_entries(
        device,
        &schedule.project(),
        &[],
        &[],
        &mut registry,
    )?;
    raster.preflight_programs(schedule, encoder)?;
    record_schedule(
        schedule,
        &raster,
        encoder,
        &[],
        |_| None,
        |_, _, _, _| unreachable!("program segment shape validated"),
    )
}

/// Records every entry of `schedule` that `completed` does not hold, in plan order, into
/// `encoder`. Every entry's timestamp slots are taken before the first is recorded, in plan
/// order, so the slot layout does not depend on how the recording proceeds.
fn record_schedule(
    schedule: crate::FrameEntries<'_>,
    raster: &crate::contracts::StockRaster,
    encoder: &mut wgpu::CommandEncoder,
    completed: &[crate::PassEntry],
    mut stamp: impl FnMut(crate::PassEntry) -> Option<crate::timing::Stamp>,
    mut feature: impl FnMut(
        usize,
        &crate::PassDeclaration,
        &mut wgpu::CommandEncoder,
        Option<&crate::timing::Stamp>,
    ) -> Result<(), crate::FrameError>,
) -> Result<(), crate::FrameError> {
    #[cfg(feature = "test-support")]
    let mut trace = match schedule {
        crate::FrameEntries::Mixed { imports, .. } => imports
            .original_packet
            .and_then(|packet| crate::contracts::ProgramTrace::begin(packet, encoder)),
        crate::FrameEntries::Declared(_) => None,
    };
    let stamps: Vec<_> = schedule
        .ordered()
        .map(|work| {
            let entry = work.entry();
            (!completed.contains(&entry))
                .then(|| stamp(entry))
                .flatten()
        })
        .collect();
    for ((index, work), stamp) in schedule.ordered().enumerate().zip(stamps) {
        let entry = work.entry();
        if completed.contains(&entry) {
            continue;
        }
        match work {
            crate::AuthoredEntry::Feature(pass) => feature(index, pass, encoder, stamp.as_ref())?,
            crate::AuthoredEntry::Program { operation, .. } => {
                raster.encode_program(
                    index,
                    (operation, &crate::DrawContext::new(entry)),
                    encoder,
                    stamp.as_ref(),
                    #[cfg(feature = "test-support")]
                    trace.as_mut(),
                );
            }
        }
    }
    #[cfg(feature = "test-support")]
    if let Some(trace) = trace {
        trace.finish();
    }
    Ok(())
}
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
        self.encode_entries(
            device,
            encoder,
            plan,
            borrowed,
            &declarations,
            super::admitted::Checks::Contract,
        )
    }

    /// Admits `plan` with `checks`, then prepares and records it. A plan that repeats one the
    /// chain admitted recently encodes with that admission's compiled plan.
    pub(super) fn encode_entries(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        borrowed: &mut [crate::BorrowedFeature<'_>],
        declarations: &[crate::FeatureDeclaration],
        checks: super::admitted::Checks,
    ) -> Result<(), crate::FrameError> {
        let entries = plan.entries.project();
        let passes = entries.passes();
        let probe = super::admitted::Probe::of(
            plan,
            declarations,
            checks,
            self.capture_resources.is_some(),
        );
        let kept = probe.as_ref().and_then(|probe| self.admitted.find(probe));
        let (raster, completed) = if let Some(raster) = kept {
            (
                raster,
                self.completed_geometry_prefix(encoder, passes, plan.views)?,
            )
        } else {
            let (raster, completed) =
                self.admit_entries(device, encoder, plan, &entries, declarations, checks)?;
            let raster = std::rc::Rc::new(raster);
            if let Some(probe) = &probe {
                self.admitted.keep(probe, std::rc::Rc::clone(&raster));
            }
            (raster, completed)
        };
        let compute = self.prepare_features(
            device,
            encoder,
            borrowed,
            crate::chain::FeaturePreparation {
                views: plan.views,
                passes,
                raster: &raster,
                declarations,
            },
            &completed,
        )?;
        let drawn = self.record_entries(
            encoder,
            entries.schedule(),
            &raster,
            &compute,
            borrowed,
            &completed,
        )?;
        self.finish_feature_draws(device, encoder, borrowed, &completed, drawn)
    }

    /// Checks `plan` in full and compiles it, taking the geometry prefix it completes after the
    /// checks that need no registry.
    fn admit_entries(
        &mut self,
        device: &wgpu::Device,
        encoder: &wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        entries: &crate::frame::ProjectedEntries<'_>,
        declarations: &[crate::FeatureDeclaration],
        checks: super::admitted::Checks,
    ) -> Result<(crate::contracts::StockRaster, Vec<crate::PassEntry>), crate::FrameError> {
        #[cfg(test)]
        super::admitted::count_checked();
        let passes = entries.passes();
        if checks == super::admitted::Checks::StockOrder {
            crate::frame::validate_stock_order(passes, declarations)?;
        }
        let native = validate_entry_inputs(entries, plan, declarations)?;
        let completed = self.completed_geometry_prefix(encoder, passes, plan.views)?;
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
            entries,
            plan.views,
            declarations,
            registry,
        )?;
        if native.is_some() {
            crate::frame::validate_products(
                passes,
                declarations,
                plan.requested,
                plan.views,
                &raster.native_outputs,
            )?;
            raster.preflight_programs(entries.schedule(), encoder)?;
        }
        Ok((raster, completed))
    }

    /// Records the frame's entries and returns what each feature's draws returned.
    fn record_entries(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        schedule: crate::FrameEntries<'_>,
        raster: &crate::contracts::StockRaster,
        compute: &crate::frame::ComputeStaging,
        borrowed: &[crate::BorrowedFeature<'_>],
        completed: &[crate::PassEntry],
    ) -> Result<FeatureDraws, crate::FrameError> {
        let mut drawn = FeatureDraws::new(borrowed.len(), self.features.len());
        record_schedule(
            schedule,
            raster,
            encoder,
            completed,
            |entry| self.stamp(crate::PassId::Geometry(entry)),
            |index, declaration, encoder, stamp| {
                let entry = declaration.entry();
                if declaration.compute.is_some() {
                    raster.encode_stock_compute(index, entry, encoder, stamp, |pass| {
                        compute.record(entry, pass)
                    })
                } else {
                    self.record_feature_raster(
                        index,
                        &crate::DrawContext::new(entry),
                        (raster, encoder, stamp),
                        borrowed,
                        &mut drawn,
                    )
                }
            },
        )?;
        Ok(drawn)
    }

    fn record_feature_raster(
        &self,
        index: usize,
        context: &crate::DrawContext,
        (raster, encoder, stamp): (
            &crate::contracts::StockRaster,
            &mut wgpu::CommandEncoder,
            Option<&crate::timing::Stamp>,
        ),
        borrowed: &[crate::BorrowedFeature<'_>],
        drawn: &mut FeatureDraws,
    ) -> Result<(), crate::FrameError> {
        let entry = context.entry;
        let declares = |declaration: &crate::FeatureDeclaration| {
            declaration.passes.iter().any(|pass| pass.entry() == entry)
        };
        #[cfg(feature = "test-support")]
        crate::entry_observation::record(crate::entry_observation::Recording::Entry(context.entry));
        #[cfg(feature = "test-support")]
        raster.encode_stock_pass(index, entry, encoder, stamp, |mut draw| {
            for (feature, records) in borrowed.iter().zip(&mut drawn.borrowed) {
                if declares(&feature.declaration) {
                    records.push(entry, feature.prepared.draw_stock(context, draw.reborrow()));
                }
            }
            for (feature, records) in self.features.iter().zip(&mut drawn.retained) {
                if declares(&feature.declaration) {
                    let prepared = feature.prepared.as_ref().expect("validated feature build");
                    records.push(entry, prepared.draw(context, draw.pass_mut()));
                }
            }
        })?;
        #[cfg(not(feature = "test-support"))]
        raster.encode_stock_pass(index, entry, encoder, stamp, |pass| {
            for (feature, records) in borrowed.iter().zip(&mut drawn.borrowed) {
                if declares(&feature.declaration) {
                    records.push(entry, feature.prepared.draw(context, pass));
                }
            }
            for (feature, records) in self.features.iter().zip(&mut drawn.retained) {
                if declares(&feature.declaration) {
                    let prepared = feature.prepared.as_ref().expect("validated feature build");
                    records.push(entry, prepared.draw(context, pass));
                }
            }
        })?;
        Ok(())
    }

    fn finish_feature_draws(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        borrowed: &mut [crate::BorrowedFeature<'_>],
        completed: &[crate::PassEntry],
        drawn: FeatureDraws,
    ) -> Result<(), crate::FrameError> {
        let mut context = crate::PrepareContext::new(device, encoder)?;
        for (feature, records) in borrowed.iter_mut().zip(drawn.borrowed) {
            feature.prepared.finish_draws(&mut context, records);
        }
        for (feature, records) in self.features.iter_mut().zip(drawn.retained) {
            if feature.completed_in(completed) {
                continue;
            }
            feature
                .prepared
                .as_mut()
                .expect("validated feature build")
                .finish_draws(&mut context, records);
        }
        self.upload_slots[self.frame_slot].extend(context.finish());
        Ok(())
    }
}

/// What every feature's draws returned in one frame, by feature: the borrowed features in their
/// order, then the chain's registered features in theirs.
struct FeatureDraws {
    borrowed: Vec<crate::DrawRecords>,
    retained: Vec<crate::DrawRecords>,
}

impl FeatureDraws {
    fn new(borrowed: usize, retained: usize) -> Self {
        Self {
            borrowed: std::iter::repeat_with(Default::default)
                .take(borrowed)
                .collect(),
            retained: std::iter::repeat_with(Default::default)
                .take(retained)
                .collect(),
        }
    }
}

fn validate_entry_inputs<'a>(
    entries: &crate::frame::ProjectedEntries<'a>,
    plan: &crate::FramePlan<'_>,
    declarations: &[crate::FeatureDeclaration],
) -> Result<Option<&'a crate::contracts::ResourceRegistry>, crate::FrameError> {
    let schedule = entries.schedule();
    let passes = entries.passes();
    schedule.validate_identities()?;
    match schedule {
        crate::FrameEntries::Declared(_) => {
            crate::frame::validate_plan(passes, declarations, plan.requested, plan.views)?;
            Ok(None)
        }
        crate::FrameEntries::Mixed { imports, .. } => {
            crate::frame::validate_views(passes, plan.views)?;
            Ok(Some(imports.registry))
        }
    }
}
