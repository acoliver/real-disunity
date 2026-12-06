//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The fit of one receiver against every caster, with nothing reused from another fit.
pub(crate) fn caster_matrix(
    instances: &Instances,
    meshes: &[MeshSelection],
    terrain: Option<Bounds>,
    receiver: Mat4,
) -> Mat4 {
    CasterScan::new(instances, meshes, &mut FitScratch::default(), &|_| true)
        .matrix(terrain, receiver)
}
