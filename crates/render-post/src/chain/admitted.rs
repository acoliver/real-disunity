//! The frame plans a chain admitted recently, so a frame that repeats one is not checked again.
//!
//! Admitting a plan of feature declarations checks it (the stock orders of a frozen plan, the
//! contract checks, the views it binds) and compiles it against a registry that imports only the
//! plan's views. Both read the passes, the feature declarations, the requested effects and, of
//! each view, its texture, resource, format and declared contents, and nothing that changes
//! between frames. A wgpu texture's format, extent, mips, layers, samples and usage are fixed when
//! it is made, and a kept view holds its texture, so the handle compares by identity for as long
//! as it is kept. So a plan equal to an admitted one in all of those passes again with the same
//! compiled result, and the frame encodes that result. Everything a frame does after admission
//! (the geometry prefix it completes, feature preparation and its refusals, and each pass's lease
//! and capture-write admission as it is encoded) runs every frame.
//!
//! A plan with native program work imports a registry, staged uploads and leases that change
//! between frames, and a capture compiles into the capture's registry, which earlier imports have
//! changed. Those are admitted in full every frame and never kept.
use std::rc::Rc;

use crate::contracts::StockRaster;
use crate::{AttachmentView, FeatureDeclaration, FramePlan, PassDeclaration};

/// Plans kept at once, most recently encoded first. The stock planner hands over up to four
/// schedules, each bound to up to six binding tables (one per frame slot and a spare).
pub(super) const KEPT: usize = 24;
/// A kept plan no frame repeated within this many admissions is dropped, so the textures of a
/// plan that no longer occurs are released after a bounded number of frames.
pub(super) const IDLE_ADMISSIONS: u64 = 64;

/// The checks an admission made, from the fewest. A plan admitted with more checks meets fewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Checks {
    /// The contract checks of [`crate::PostChain::encode_geometry`].
    Contract,
    /// Those and the stock orders [`crate::PostChain::encode_frozen`] also admits.
    StockOrder,
}

/// What admitting a frame's plan reads, borrowed from the frame.
pub(super) struct Probe<'a> {
    checks: Checks,
    passes: &'a [PassDeclaration],
    declarations: &'a [FeatureDeclaration],
    requested: &'a [&'static str],
    views: &'a [AttachmentView],
}

impl<'a> Probe<'a> {
    /// The probe of `plan`, or `None` for a plan that is admitted in full every frame: one with
    /// native program work, or one compiled into a capture's registry (`capture`).
    pub(super) fn of(
        plan: &FramePlan<'a>,
        declarations: &'a [FeatureDeclaration],
        checks: Checks,
        capture: bool,
    ) -> Option<Self> {
        match plan.entries {
            crate::FrameEntries::Declared(passes) if !capture => Some(Self {
                checks,
                passes,
                declarations,
                requested: plan.requested,
                views: plan.views,
            }),
            _ => None,
        }
    }
}

/// An admitted plan: what its admission read, owned, and what it compiled to.
struct Admitted {
    checks: Checks,
    passes: Vec<PassDeclaration>,
    declarations: Vec<FeatureDeclaration>,
    requested: Vec<&'static str>,
    views: Vec<AttachmentView>,
    raster: Rc<StockRaster>,
    /// The admission that last encoded it.
    used: u64,
}

impl Admitted {
    /// Whether admitting `probe` would read what this admission read. The views come first: they
    /// are what differs between the frame slots of one plan.
    fn admits(&self, probe: &Probe<'_>) -> bool {
        self.checks >= probe.checks
            && self.views.len() == probe.views.len()
            && self
                .views
                .iter()
                .zip(probe.views)
                .all(|(kept, view)| kept.binds_like(view))
            && self.passes.as_slice() == probe.passes
            && self.declarations.as_slice() == probe.declarations
            && self.requested.as_slice() == probe.requested
    }
}

/// The plans a chain admitted recently, most recently encoded first.
#[derive(Default)]
pub(super) struct AdmittedPlans {
    plans: Vec<Admitted>,
    admissions: u64,
}

impl AdmittedPlans {
    /// The compiled plan of an admitted plan `probe` repeats, if one is kept. Each call is one
    /// admission, and drops the plans that have been idle too long.
    pub(super) fn find(&mut self, probe: &Probe<'_>) -> Option<Rc<StockRaster>> {
        self.admissions += 1;
        let now = self.admissions;
        self.plans.retain(|plan| now - plan.used <= IDLE_ADMISSIONS);
        let index = self.plans.iter().position(|plan| plan.admits(probe))?;
        self.plans[..=index].rotate_right(1);
        let plan = &mut self.plans[0];
        plan.used = now;
        Some(Rc::clone(&plan.raster))
    }

    /// Keeps the plan `probe` read, which this admission checked and compiled to `raster`.
    pub(super) fn keep(&mut self, probe: &Probe<'_>, raster: Rc<StockRaster>) {
        self.plans.insert(
            0,
            Admitted {
                checks: probe.checks,
                passes: probe.passes.to_vec(),
                declarations: probe.declarations.to_vec(),
                requested: probe.requested.to_vec(),
                views: probe.views.to_vec(),
                raster,
                used: self.admissions,
            },
        );
        self.plans.truncate(KEPT);
    }

    /// Drops every kept plan and the textures it holds.
    pub(super) fn clear(&mut self) {
        self.plans.clear();
    }
}

#[cfg(test)]
thread_local! {
    static CHECKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a plan admitted in full on this thread.
#[cfg(test)]
pub(super) fn count_checked() {
    CHECKED.set(CHECKED.get() + 1);
}

/// The plans admitted in full on this thread so far.
#[cfg(test)]
fn checked() -> usize {
    CHECKED.get()
}

#[cfg(test)]
#[path = "admitted_tests.rs"]
mod tests;
