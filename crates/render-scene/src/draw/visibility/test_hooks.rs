//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;
use worldrunner_render_gpu::tasks::RenderTasks;

/// The pool the selection tests run on, as large as a frame's selection may use.
pub(super) fn tasks() -> &'static RenderTasks {
    &pools()[2]
}

/// Pools of one, two and many threads, built once for every test.
pub(super) fn pools() -> &'static [RenderTasks; 3] {
    static POOLS: std::sync::OnceLock<[RenderTasks; 3]> = std::sync::OnceLock::new();
    POOLS.get_or_init(|| [1, 2, 12].map(RenderTasks::new))
}

impl MeshSelection {
    pub fn lod(&self, distance_squared: u128, scale_millionths: Option<u32>) -> usize {
        let mut ceilings = vec![0; self.levels()];
        self.scaled_ceilings(scale_millionths, &mut ceilings);
        Self::level(distance_squared, &ceilings)
    }

    /// Reference for the cached path in `placement`; tests compare the two bit for bit.
    pub(super) fn material_bounds(
        &self,
        transform: &SceneTransform,
        wind: Vec3,
        curved: Option<crate::foliage_bend::FoliageBend>,
        impostor: [f32; 3],
        relief_stretch: f32,
    ) -> Bounds {
        self.wind_bounds(transform, wind, curved, [impostor[0], impostor[2]], 0.0)
            .expanded(Vec3::splat(
                impostor[2] * model_matrix(transform).x_axis.truncate().length(),
            ))
            .expanded(impostor_extent(
                [0.0, impostor[1]],
                transform,
                relief_stretch,
            ))
    }

    pub(super) fn placement_bounds(
        &self,
        instances: &Instances,
        transform: &SceneTransform,
        material: usize,
        stretch: f32,
    ) -> Bounds {
        let bounds_for = |material: usize| {
            self.material_bounds(
                transform,
                instances.wind_extents[material],
                instances.curved_wind[material],
                instances.impostor_extents[material],
                stretch,
            )
        };
        let mut bounds = bounds_for(material);
        for slot in self.material_slots.iter().flatten().flatten() {
            let other = bounds_for(slot.material().raw() as usize);
            bounds.min = bounds.min.min(other.min);
            bounds.max = bounds.max.max(other.max);
        }
        bounds
    }
}

/// The scaled ceiling test before `scaled_ceiling`, kept as its reference.
pub(crate) fn within_ceiling(distance: u128, ceiling: u128, scale: Option<u32>) -> bool {
    const UNIT_SQUARED: u128 = 1_000_000_000_000;
    let Some(scale) = scale else {
        return distance <= ceiling;
    };
    let scale_squared = u128::from(scale) * u128::from(scale);
    // Compare the rational quotients first. Only the remainders need cross
    // multiplication, bounded by 10^28 even when the squared distances fill u128.
    match (distance / scale_squared).cmp(&(ceiling / UNIT_SQUARED)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => {
            (distance % scale_squared) * UNIT_SQUARED <= (ceiling % UNIT_SQUARED) * scale_squared
        }
    }
}

pub(crate) fn impostor_extent(extents: [f32; 2], transform: &SceneTransform, stretch: f32) -> Vec3 {
    let scale = model_matrix(transform).x_axis.truncate().length();
    Vec3::splat(extents[0] * scale + extents[1] * stretch)
}
