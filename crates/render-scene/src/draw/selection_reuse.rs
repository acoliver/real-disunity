//! Per-view object selections and shadow caster fits, reused while their inputs are unchanged.
//!
//! A selection depends on the placements, the fixed mesh and material tables, the view matrix,
//! the eye position and whether only casters count. Placements change only through batch edits,
//! which `Instances::edits` counts, so equal keys select the same ranges. Several passes share
//! the camera view each frame, and a still view repeats every frame. Caster fits depend on the
//! placements, the terrain bounds (fixed after upload) and the receiver matrix.
use std::{collections::VecDeque, sync::Arc};

use super::visibility::Selection;
use super::{FrameUniform, SceneGpu};

/// A shadow cascade a view is selected for: its position among the scene's cascades and the
/// matrix of its shadow map.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShadowCascade {
    pub index: u32,
    pub matrix: glam::Mat4,
}

/// Index of the camera in `SceneGpu::views`; shadow cascade `n` is at `n + 1`.
pub(super) const CAMERA: usize = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    edits: u64,
    matrix: [u32; 16],
    eye: [i64; 3],
    fade_eye: [u32; 3],
    casters_only: bool,
    /// Generation of the cascade's slice hull; zero without one.
    slice: u64,
}

impl Key {
    fn new(edits: u64, matrix: glam::Mat4, frame: &FrameUniform, casters_only: bool) -> Self {
        Self {
            edits,
            matrix: matrix.to_cols_array().map(f32::to_bits),
            eye: frame.camera_position_millimeters,
            fade_eye: frame.camera_position.to_array().map(f32::to_bits),
            casters_only,
            slice: 0,
        }
    }
}

/// The selection a view last published and the one it last built.
#[derive(Debug, Default)]
pub(super) struct View {
    pub published: Arc<parking_lot::RwLock<Arc<Selection>>>,
    built: parking_lot::RwLock<Option<(Key, Arc<Selection>)>>,
    pub compaction: super::compaction::Compaction,
    pub slice: super::slice_hull::CascadeSlice,
    #[cfg(test)]
    pub rebuilds: crossbeam_utils::atomic::AtomicCell<usize>,
}

/// Instance edit count and receiver matrix bits.
type CasterKey = (u64, [u32; 16]);

/// Recent caster fits, at most one per shadow cascade.
#[derive(Debug, Default)]
pub(super) struct CasterFits {
    fits: parking_lot::RwLock<VecDeque<(CasterKey, glam::Mat4)>>,
    scratch: parking_lot::RwLock<super::visibility::FitScratch>,
    #[cfg(test)]
    pub computed: crossbeam_utils::atomic::AtomicCell<usize>,
}

pub(super) fn view_index(cascade: Option<ShadowCascade>) -> usize {
    cascade.map_or(CAMERA, |cascade| cascade.index as usize + 1)
}

impl SceneGpu {
    fn view_matrix(cascade: Option<ShadowCascade>, frame: &FrameUniform) -> glam::Mat4 {
        cascade.map_or(frame.selection_view_projection(), |cascade| cascade.matrix)
    }

    /// Identifies the inputs of the selection `select_objects` returns for the same arguments.
    pub(super) fn selection_key(
        &self,
        cascade: Option<ShadowCascade>,
        frame: &FrameUniform,
    ) -> Key {
        self.selection_key_at(self.instances.edits(), cascade, frame)
    }

    /// `selection_key` for a caller that already read the placements' edit count.
    pub(super) fn selection_key_at(
        &self,
        edits: u64,
        cascade: Option<ShadowCascade>,
        frame: &FrameUniform,
    ) -> Key {
        let mut key = Key::new(
            edits,
            Self::view_matrix(cascade, frame),
            frame,
            cascade.is_some(),
        );
        key.slice = self.slice_generation(cascade);
        key
    }

    /// The generation of the slice hull `view_slice` returns, which is all a key needs of it.
    fn slice_generation(&self, cascade: Option<ShadowCascade>) -> u64 {
        let Some(ShadowCascade { matrix, .. }) = cascade else {
            return 0;
        };
        #[cfg(test)]
        if super::slice_hull::UNCULLED.get() {
            return 0;
        }
        self.views[view_index(cascade)]
            .slice
            .generation_for(matrix)
            .unwrap_or(0)
    }

    fn view_slice(
        &self,
        cascade: Option<ShadowCascade>,
    ) -> Option<(super::slice_hull::SliceHull, u64)> {
        let ShadowCascade { matrix, .. } = cascade?;
        #[cfg(test)]
        if super::slice_hull::UNCULLED.get() {
            return None;
        }
        self.views[view_index(cascade)].slice.for_matrix(matrix)
    }

    /// Selects the camera view, or a cascade when `cascade` is given.
    pub(super) fn select_objects(
        &self,
        cascade: Option<ShadowCascade>,
        frame: &FrameUniform,
    ) -> Arc<Selection> {
        self.select_views(&[cascade], frame);
        self.views[view_index(cascade)]
            .built
            .read()
            .as_ref()
            .map(|(_, selection)| Arc::clone(selection))
            .expect("a selected view")
    }

    /// Builds the selection of every view in `views` whose inputs changed since it was last
    /// built, on as many of the render task pool's threads as the work is worth. The views read
    /// the same placements and fill a shared memo of each placement's level for the frame's eye,
    /// and each writes only its own selection, so their results do not depend on one another or
    /// on the order they run in.
    pub(super) fn select_views(&self, views: &[Option<ShadowCascade>], frame: &FrameUniform) {
        let mut jobs: Vec<(usize, Key, glam::Mat4, Selection)> = Vec::new();
        for &cascade in views {
            let index = view_index(cascade);
            let key = self.selection_key(cascade, frame);
            let view = &self.views[index];
            if jobs.iter().any(|(queued, ..)| *queued == index)
                || view
                    .built
                    .read()
                    .as_ref()
                    .is_some_and(|(built, _)| *built == key)
            {
                continue;
            }
            // Selecting resets everything but these, so a view starts from what it last held
            // only in capacity: the previous result may still be lent to a pass.
            let mut selection = Selection::with_capacity(
                view.built
                    .read()
                    .as_ref()
                    .map_or(0, |(_, built)| built.ranges.len()),
            );
            selection.casters_only = key.casters_only;
            selection.gpu_cull_candidates = cascade.is_some();
            selection.slice = self.view_slice(cascade).map(|(hull, _)| hull);
            jobs.push((index, key, Self::view_matrix(cascade, frame), selection));
        }
        if jobs.is_empty() {
            return;
        }
        super::visibility::with_placements(
            &self.instances,
            &self.mesh_selection,
            frame.camera_position_millimeters,
            frame.camera_position,
            &self.placement_rows,
            |placements| {
                let mut views: Vec<_> = jobs
                    .iter_mut()
                    .map(|(_, _, matrix, selection)| (*matrix, selection))
                    .collect();
                let threads = placements.threads_for(
                    views.len(),
                    super::visibility::selection_threads(&self.tasks),
                );
                placements.select_each(&mut views, &self.tasks, threads);
            },
        );
        for (index, key, _, selection) in jobs {
            let view = &self.views[index];
            #[cfg(test)]
            view.rebuilds.store(view.rebuilds.load() + 1);
            *view.built.write() = Some((key, Arc::new(selection)));
        }
    }

    /// Whether an animated caster inside the light volume of `matrix` moves by a texel of a map of
    /// `resolution` texels, so a map drawn with `matrix` is out of date on the next frame.
    pub(crate) fn animated_caster_moves_texel(&self, matrix: glam::Mat4, resolution: u32) -> bool {
        super::visibility::animated_reach(&self.instances, &self.mesh_selection, matrix, resolution)
    }

    /// Replaces each receiver with its fit over the casters, as the cascades of a frame ask for
    /// them. Fits made for an unchanged receiver while no placement changed are reused, and the
    /// rest share one borrow of every batch's casters.
    pub(crate) fn caster_matrices(&self, receivers: &mut [glam::Mat4]) {
        let edits = self.instances.edits();
        let terrain = self.terrain.as_ref().map(|terrain| terrain.bounds);
        let mut fits = self.caster_fits.fits.write();
        let mut scratch = self.caster_fits.scratch.write();
        let eligible = |material| self.objects.casts_shadow(material);
        let mut scan = super::visibility::CasterScan::new(
            &self.instances,
            &self.mesh_selection,
            &mut scratch,
            self.blend_summary.filters_casters().then_some(&eligible),
        );
        for receiver in receivers {
            let key = (edits, receiver.to_cols_array().map(f32::to_bits));
            if let Some((_, fit)) = fits.iter().find(|(cached, _)| *cached == key) {
                *receiver = *fit;
                continue;
            }
            #[cfg(test)]
            self.caster_fits
                .computed
                .store(self.caster_fits.computed.load() + 1);
            let fit = scan.matrix(terrain, *receiver);
            if fits.len() == self.views.len() - 1 {
                fits.pop_front();
            }
            fits.push_back((key, fit));
            *receiver = fit;
        }
    }
}

#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod test_hooks;
