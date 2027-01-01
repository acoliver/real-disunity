//! The sky draw of a frame's script.
//!
//! A sky is a mesh around the camera drawn with every pass of the sky material. It is drawn as any
//! mesh draw is, under a view of its own: the matrices the record names, or the ones the script set
//! last, with every vertex at the far plane. The script's view is put back after the draw, so the
//! work that follows keeps it.

use glam::{Mat4, Vec3};
use worldrunner_world_simulation::graphics::MaterialId;

use super::super::frame::{Mapper, Skip};
use super::super::mesh_draw::MeshDraw;
use super::super::record_set::RecordSet;

/// The size of the sky mesh around the camera. Depth does not come from it, so it only has to
/// reach past the near plane and the sides of an orthographic view.
const SKY_SCALE: f32 = 1000.0;

impl Mapper<'_> {
    /// The record of the sky `mesh` drawn with `material`, centred on the eye of the view it is
    /// drawn with. A sky before any camera setup has no view to draw with.
    pub(super) fn draw_skybox(
        &mut self,
        mesh: u64,
        material: MaterialId,
        view: Option<&[f32; 16]>,
        projection: Option<&[f32; 16]>,
    ) -> Result<RecordSet, Skip> {
        let setup = self.script.camera.as_mut().ok_or(Skip::UnboundTarget)?;
        let kept = (setup.view, setup.projection);
        setup.view = view.map_or(kept.0, Mat4::from_cols_array);
        setup.projection = projection.map_or(kept.1, Mat4::from_cols_array);
        setup.sky = true;
        let eye = setup.view.inverse().w_axis.truncate();
        let matrix = Mat4::from_translation(eye) * Mat4::from_scale(Vec3::splat(SKY_SCALE));
        let drawn = self.draw_mesh(
            MeshDraw {
                mesh,
                submesh: 0,
                material,
                pass: -1,
            },
            &matrix.to_cols_array(),
            None,
            1,
        );
        if let Some(setup) = self.script.camera.as_mut() {
            (setup.view, setup.projection) = kept;
            setup.sky = false;
        }
        drawn
    }
}
