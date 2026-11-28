//! The frame group the stock surface passes bind at set 0, which a game pass binds to read the
//! frame uniform and project the scene's decals exactly as the stock surfaces do.
use super::lent::{FrameInputError, Lent};
use std::cell::RefCell;
use std::rc::Rc;
use worldrunner_render_program::runtime::ExternalSet;

/// The stock frame group: the frame uniform at binding 0, the decal block at 1, the decal
/// albedo, normal and surface arrays at 2, 4 and 5 with their sampler at 3, and the
/// previous-frame block at 6.
///
/// A program that reads it lends [`Self::set`] to the runtime
/// (`ProgramRuntime::graphics_program_in`) instead of declaring those bindings, appends
/// [`SCENE_DECALS_WGSL`](crate::shader::SCENE_DECALS_WGSL) to the engine's lighting WGSL to call
/// `scene_project_decals`, and binds [`Self::group`] at set 0 in `draw`, before it records. The
/// group is the renderer's own: bind it in the frame that lent it and never keep it.
#[derive(Clone, Debug)]
pub struct FrameSceneGroup {
    set: ExternalSet,
    drawing: Rc<RefCell<Option<wgpu::BindGroup>>>,
}

impl FrameSceneGroup {
    pub(crate) fn new(
        (layout, drawing): (wgpu::BindGroupLayout, Rc<RefCell<Option<wgpu::BindGroup>>>),
    ) -> Self {
        Self {
            set: ExternalSet {
                set: 0,
                layout,
                bindings: crate::terrain::program::frame_bindings(),
            },
            drawing,
        }
    }

    /// The set a program lends for the group: set 0, the group's layout, and the bindings the
    /// stock surface programs declare for it.
    pub fn set(&self) -> &ExternalSet {
        &self.set
    }

    /// The group of the frame being drawn. The frame commits its uniform and decals after the
    /// features prepare, so read it in `draw`.
    ///
    /// # Panics
    /// Before the first frame has committed its group, which no pass draws before.
    pub fn group(&self) -> wgpu::BindGroup {
        self.drawing
            .borrow()
            .clone()
            .expect("a frame commits its group before its passes draw")
    }
}

/// Where a game reads the stock frame group. Every route publishes it with the scene's
/// textures, before any feature prepares, and so does a depth prefix submitted ahead of the
/// frame.
#[derive(Clone, Debug, Default)]
pub struct FrameSceneGroupHandle(Lent<FrameSceneGroup>);

impl FrameSceneGroupHandle {
    /// The frame group of the frame now being prepared.
    ///
    /// # Errors
    /// [`FrameInputError::OutsideFrame`] outside a frame and [`FrameInputError::NotPrepared`]
    /// before the route has published it.
    pub fn current(&self) -> Result<FrameSceneGroup, FrameInputError> {
        self.0.current()
    }

    pub(crate) fn publish(&self, group: impl FnOnce() -> FrameSceneGroup) {
        self.0.publish_with(group);
    }
}
