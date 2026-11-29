//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl MeshSelection {
    /// `fade_empty` for one placement whose inputs are computed on the spot.
    pub(in super::super) fn fade_empty_alone(
        &self,
        fades: &[Fade],
        object: worldrunner_render_plan::SceneObject,
        lod: usize,
        eye: Vec3,
    ) -> bool {
        use crate::instances::fade::Anchor;
        let mut references = Vec::new();
        for reference in fades.iter().filter_map(|fade| fade.reference()) {
            if !references.contains(&reference) {
                references.push(reference);
            }
        }
        let anchors: Vec<_> = references
            .iter()
            .map(|&reference| Anchor::referenced(object.transform(), reference))
            .collect();
        let slot = Slot {
            ceilings: &[],
            fade: crate::instances::slot_bounds::SlotFade {
                band: object.fade().map(crate::geometry::fade_band_meters),
                origin: crate::geometry::millimeters_to_meters(
                    object.transform().position_millimeters,
                )
                .to_array(),
            },
            references: &references,
            anchors: &anchors,
        };
        self.fade_empty(fades, object.material(), &slot, lod, eye)
    }
}
