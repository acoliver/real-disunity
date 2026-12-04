//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Fade {
    /// `empty` for one placement measured on its own.
    pub(crate) fn empty_alone(
        self,
        object: worldrunner_render_plan::SceneObject,
        eye: Vec3,
    ) -> bool {
        let references: Vec<_> = self.reference.into_iter().collect();
        let anchors: Vec<_> = references
            .iter()
            .map(|&reference| Anchor::referenced(object.transform(), reference))
            .collect();
        let origin =
            crate::geometry::millimeters_to_meters(object.transform().position_millimeters);
        let mut distances = Distances::new(eye, origin.to_array(), &references, &anchors);
        self.empty(object.fade().map(fade_band_meters), &mut distances)
    }

    pub(super) fn distance(self, object: worldrunner_render_plan::SceneObject, eye: Vec3) -> Span {
        self.reference
            .map_or_else(
                || {
                    let origin = crate::geometry::millimeters_to_meters(
                        object.transform().position_millimeters,
                    );
                    Anchor::origin(origin.to_array())
                },
                |reference| Anchor::referenced(object.transform(), reference),
            )
            .span(eye)
    }
}
