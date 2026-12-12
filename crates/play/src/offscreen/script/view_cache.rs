//! The view layer of the draws under one view setup.
//!
//! A mesh, procedural or list draw reads the view the script set up last, and building that layer
//! costs several matrix inverses and a dozen named values. The layer depends on the view and
//! projection, the size of the bound target, the camera's orthographic half height and whether it
//! draws to a texture or the screen, so it is built once for each distinct set of those and the
//! draws after it hold the same allocation. A build packs the view's global blocks once for each
//! allocation, which is what makes the sharing matter downstream.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use worldrunner_render_program::layers::PropertyLayer;

use super::super::builtins::{ProjectionTarget, view_layer};
use super::super::frame::{Mapper, Skip, fills_target};
use super::CameraSetup;

/// What the view layer is a function of.
#[derive(Clone, Copy, PartialEq)]
struct ViewInputs {
    view: Mat4,
    projection: Mat4,
    size: Option<[u32; 2]>,
    half_height: Option<f32>,
    destination: ProjectionTarget,
}

impl ViewInputs {
    fn of(setup: &CameraSetup, size: Option<[u32; 2]>) -> Self {
        Self {
            view: setup.view,
            projection: setup.projection,
            size,
            half_height: setup.half_height,
            destination: setup.destination,
        }
    }

    fn build(&self) -> PropertyLayer {
        view_layer(
            &self.view,
            &self.projection,
            self.size,
            self.half_height,
            self.destination,
        )
    }
}

/// The layer built for the inputs the last draw had, and the eye it puts the camera at.
struct Held {
    inputs: ViewInputs,
    layer: Arc<PropertyLayer>,
    eye: Vec3,
}

/// The view layers of a frame's script. A frame has one view at a time, so the last one is all it
/// keeps.
#[derive(Default)]
pub(super) struct ViewCache {
    held: Option<Held>,
    /// The layer of the draws before any view was set up.
    empty: Arc<PropertyLayer>,
}

impl ViewCache {
    fn layer_for(&mut self, inputs: ViewInputs, built: &mut usize) -> (Arc<PropertyLayer>, Vec3) {
        if let Some(held) = self.held.as_ref().filter(|held| held.inputs == inputs) {
            return (Arc::clone(&held.layer), held.eye);
        }
        *built += 1;
        let layer = Arc::new(inputs.build());
        let eye = inputs.view.inverse().w_axis.truncate();
        self.held = Some(Held {
            inputs,
            layer: Arc::clone(&layer),
            eye,
        });
        (layer, eye)
    }
}

impl Mapper<'_> {
    /// The values of the view the draws at this place use, and where its eye is: the camera the
    /// script set up, with the view and projection it set last, or no values before any setup. A
    /// camera that draws to a part of its target is not drawn. Draws under the same setup get the
    /// same allocation.
    pub(in crate::offscreen) fn current_view(
        &mut self,
    ) -> Result<(Arc<PropertyLayer>, Vec3), Skip> {
        let size = self.target_size();
        let views = &mut self.script.views;
        match &self.script.camera {
            Some(setup) if !fills_target(setup.viewport) => Err(Skip::PartialViewport),
            Some(setup) => Ok(views.layer_for(
                ViewInputs::of(setup, size),
                &mut self.report.view_layers_built,
            )),
            None => Ok((Arc::clone(&views.empty), Vec3::ZERO)),
        }
    }
}
