//! The inputs of a prepared frame that the change feed does not record.
use crate::World;

/// The state a prepared frame reads without a feed row. A consumer that kept a frame compares the
/// value it took beside the frame with the current one: equal values mean none of these inputs
/// moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnfedInputs {
    /// Moves whenever a mesh slot's material contents can have changed.
    pub material_epoch: u64,
}

impl World {
    /// The inputs of a prepared frame that write no feed row.
    pub fn unfed_presentation_inputs(&self) -> UnfedInputs {
        UnfedInputs {
            material_epoch: self.mesh_material_epoch(),
        }
    }
}
