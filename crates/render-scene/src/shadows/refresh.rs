use glam::Vec3;
use worldrunner_render_shadow::{CascadeRefreshInput, CascadeRefreshState, RefreshReason};

use super::{DirectionalShadowSettings, cascades::CascadeViews};
use crate::terrain::streaming::TerrainChunk;

#[derive(Clone, Debug, Default)]
pub(super) struct RefreshCache {
    pub states: [CascadeRefreshState; 4],
    bias: [f32; 4],
    frame: u64,
    key: Option<RefreshKey>,
    pub capture: bool,
    /// Latest localized caster change these states have been checked against.
    caster_seen: u64,
    /// Slice hull each retained map's casters were culled to; none when unculled.
    slices: [Option<crate::draw::SliceHull>; 4],
    /// Own chunks each retained map was rendered with; none when its cascade cast the camera's.
    chunks: [Option<Vec<TerrainChunk>>; 4],
}

/// Texels a stored slice hull extends beyond the one required, so that small camera motion
/// and projection jitter keep reusing a cascade's selection and retained map.
const SLICE_SLACK_TEXELS: f32 = 32.0;

#[derive(Clone, Debug, PartialEq)]
struct RefreshKey {
    camera_splits: bool,
    no_receivers: bool,
    size: [u32; 2],
    layers: usize,
}

impl RefreshCache {
    pub fn clone_for_frame(&self, map_replaced: bool) -> Self {
        let mut next = self.clone();
        if map_replaced {
            next.invalidate();
        }
        next
    }

    pub fn publish(
        self,
        encoder: &wgpu::CommandEncoder,
        destination: &std::sync::Arc<parking_lot::RwLock<Self>>,
    ) -> Result<(), super::ShadowError> {
        let state = destination.clone();
        crate::compositor::publication::encode(encoder, destination, move || {
            *state.write() = self;
        })
        .map_err(worldrunner_render_post::FrameError::from)?;
        Ok(())
    }

    pub fn invalidate(&mut self) {
        for state in &mut self.states {
            state.invalidate();
        }
    }

    /// Invalidates only the retained cascades whose maps a caster change can reach.
    fn invalidate_touched(&mut self, gpu: &crate::draw::SceneGpu) {
        for state in &mut self.states {
            if state
                .matrix()
                .is_some_and(|matrix| gpu.casters_changed_within(self.caster_seen, matrix))
            {
                state.invalidate();
            }
        }
        self.caster_seen = gpu.caster_sequence();
    }

    /// Invalidates a retained map whose casters were culled to a slice that no longer
    /// covers the receivers sampling it.
    fn invalidate_uncovered(
        &mut self,
        index: usize,
        cascades: &CascadeViews,
        settings: DirectionalShadowSettings,
    ) {
        let state = &mut self.states[index];
        let Some(matrix) = state.matrix() else {
            return;
        };
        let required = cascades.slice_hull(index, matrix, settings);
        if invalidate_uncovered(
            matrix,
            cascades.matrices[index],
            cascades.slices.get(index).and_then(Option::as_ref),
            required.as_ref(),
            self.slices[index].as_ref(),
        ) {
            state.invalidate();
        }
    }

    pub fn prepare(
        &mut self,
        gpu: &crate::draw::SceneGpu,
        cascades: &mut CascadeViews,
        settings: DirectionalShadowSettings,
        sun: Vec3,
        size: [u32; 2],
        enabled: bool,
    ) -> [bool; 4] {
        if !enabled {
            cascades.no_receivers = true;
            return [false; 4];
        }
        let key = RefreshKey {
            camera_splits: cascades.camera_splits,
            no_receivers: cascades.no_receivers,
            size,
            layers: cascades.matrices.len(),
        };
        if self.key.as_ref() != Some(&key) {
            self.invalidate();
        }
        self.key = Some(key);
        let mut refresh = [false; 4];
        let count = cascades.matrices.len();
        for (index, refreshed) in refresh.iter_mut().enumerate().take(count) {
            self.invalidate_uncovered(index, cascades, settings);
            let input = CascadeRefreshInput {
                frame: self.frame,
                matrix: cascades.matrices[index],
                toward_light: sun,
                resolution: settings.resolution,
                generation: gpu.shadow_caster_generation(index),
                casters_changed: gpu.shadow_caster_chunks(index) != self.chunks[index],
                capture: self.capture,
            };
            *refreshed = self.refresh_cascade(gpu, cascades, index, input, settings);
        }
        self.frame = self.frame.wrapping_add(1);
        self.capture = false;
        refresh
    }

    /// Whether an eligible retained map must redraw. A moved projection only matters without a
    /// slice: a camera split's slice either still covers the receivers or was invalidated already.
    /// An animated caster that moves by a texel of the map redraws it whatever the projection.
    fn eligible_map_moved(
        &self,
        gpu: &crate::draw::SceneGpu,
        cascades: &CascadeViews,
        index: usize,
        input: CascadeRefreshInput,
        settings: DirectionalShadowSettings,
    ) -> bool {
        let projection_moved =
            !cascades.camera_splits && self.states[index].matrix() != Some(input.matrix);
        projection_moved || gpu.animated_caster_moves_texel(input.matrix, settings.resolution)
    }

    /// Records a refresh of cascade `index`, with the slice its casters are culled to, or
    /// restores the retained map's matrix and bias. Returns whether it refreshes.
    fn refresh_cascade(
        &mut self,
        gpu: &crate::draw::SceneGpu,
        cascades: &mut CascadeViews,
        index: usize,
        input: CascadeRefreshInput,
        settings: DirectionalShadowSettings,
    ) -> bool {
        let reason = match settings
            .refresh_policy
            .reason(index, &self.states[index], input)
        {
            Some(RefreshReason::Interval)
                if !self.eligible_map_moved(gpu, cascades, index, input, settings) =>
            {
                None
            }
            reason => reason,
        };
        let Some(reason) = reason else {
            cascades.matrices[index] = self.states[index].matrix().expect("rendered cascade");
            cascades.depth_bias[index] = self.bias[index];
            return false;
        };
        self.states[index].record(input, reason);
        self.bias[index] = cascades.depth_bias[index];
        self.chunks[index] = gpu.shadow_caster_chunks(index);
        let required = cascades.slice_hull(index, input.matrix, settings);
        let slack = SLICE_SLACK_TEXELS * 2.0
            / f32::from(u16::try_from(settings.resolution).expect("bounded resolution"));
        self.slices[index] = gpu.cascade_slice(index, input.matrix, required.as_ref(), slack);
        true
    }
}

impl super::ShadowedScene {
    pub(super) fn refresh_for_frame(&mut self, replaced: bool) -> RefreshCache {
        // Cascades draw the resident streaming chunks. A change to them reaches the
        // refresh policy through the caster generation, not as a per-frame invalidation.
        // Moved placements invalidate only the cascades they touch. Changes stay pending
        // until a submitted frame has checked them.
        let committed = self.refresh.read().caster_seen;
        self.gpu.forget_caster_changes_through(committed);
        let mut next = self.refresh.read().clone_for_frame(replaced);
        next.invalidate_touched(&self.gpu);
        next
    }

    /// Invalidates every retained cascade on the next submitted frame.
    pub fn invalidate_shadows(&mut self) {
        self.refresh.write().invalidate();
    }

    /// Requests fresh maps for the next submitted capture. Abandoned encoders
    /// leave the request pending. Call before encoding any capture readback.
    pub fn request_shadow_capture(&mut self) {
        self.refresh.write().capture = true;
    }

    /// Evidence for the maps used by receivers in the last submitted frame.
    pub fn cascade_refresh_states(&self) -> [CascadeRefreshState; 4] {
        self.refresh.read().states
    }
}

// The retained depth row can tilt, so test all corners of the candidate's near plane.
fn depth_interval_outside(retained: glam::Mat4, candidate: glam::Mat4) -> bool {
    let candidate_to_retained = retained * candidate.inverse();
    let tolerance = 4.0 * f32::EPSILON;
    (0..4).any(|corner| {
        let clip = Vec3::new(
            if corner & 1 == 0 { -1.0 } else { 1.0 },
            if corner & 2 == 0 { -1.0 } else { 1.0 },
            0.0,
        );
        candidate_to_retained.project_point3(clip).z < -tolerance
    })
}

fn clip_square() -> crate::draw::SliceHull {
    crate::draw::SliceHull::new(
        &[
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
        ],
        glam::Mat4::IDENTITY,
        0.0,
    )
}

fn invalidate_uncovered(
    matrix: glam::Mat4,
    candidate: glam::Mat4,
    corners: Option<&[Vec3; 8]>,
    required: Option<&crate::draw::SliceHull>,
    rendered: Option<&crate::draw::SliceHull>,
) -> bool {
    let Some(required) = required else {
        return false;
    };
    let depth_outside = corners.is_some_and(|corners| {
        corners.iter().any(|corner| {
            let depth = matrix.project_point3(*corner).z;
            !(0.0..=1.0).contains(&depth)
        })
    }) || depth_interval_outside(matrix, candidate);
    depth_outside
        || rendered.map_or_else(
            || !clip_square().contains(required),
            |rendered| !rendered.contains(required),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(size: [u32; 2], layers: usize) -> RefreshKey {
        RefreshKey {
            camera_splits: true,
            no_receivers: false,
            size,
            layers,
        }
    }

    fn hull(low: f32, high: f32) -> crate::draw::SliceHull {
        crate::draw::SliceHull::new(
            &[
                Vec3::new(low, low, 0.0),
                Vec3::new(high, low, 0.0),
                Vec3::new(high, high, 0.0),
                Vec3::new(low, high, 0.0),
            ],
            glam::Mat4::IDENTITY,
            0.0,
        )
    }

    #[test]
    fn retained_slice_stays_when_new_split_is_inside_xy_and_depth() {
        let corners = corners(-0.8, 0.8, 0.2, 0.9);
        assert!(!invalidate_uncovered(
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            Some(&corners),
            Some(&hull(-0.8, 0.8)),
            Some(&hull(-0.9, 0.9)),
        ));
    }

    #[test]
    fn retained_slice_invalidates_when_new_split_leaves_xy() {
        let corners = corners(-1.1, -0.9, 0.2, 0.9);
        assert!(invalidate_uncovered(
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            Some(&corners),
            Some(&hull(-1.1, -0.9)),
            Some(&hull(-0.8, 0.8)),
        ));
    }

    #[test]
    fn retained_slice_invalidates_when_new_split_leaves_depth() {
        let corners = corners(-0.8, 0.8, 0.2, 1.1);
        assert!(invalidate_uncovered(
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            Some(&corners),
            Some(&hull(-0.8, 0.8)),
            Some(&hull(-0.9, 0.9)),
        ));
    }

    #[test]
    fn unculled_map_uses_clip_square_for_required_hull() {
        let corners = corners(-0.8, 0.8, 0.2, 0.9);
        assert!(!invalidate_uncovered(
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            Some(&corners),
            Some(&hull(-0.8, 0.8)),
            None,
        ));
        assert!(invalidate_uncovered(
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            Some(&corners),
            Some(&hull(1.1, 1.3)),
            None,
        ));
    }

    #[test]
    fn depth_interval_allows_xy_snap_and_rejects_near_plane_motion() {
        let direction = Vec3::new(0.3, -0.8, 0.5).normalize();
        let light_rotation = glam::Quat::from_rotation_arc(Vec3::Z, direction);
        let projection = glam::Mat4::from_scale(Vec3::new(1.0 / 250.0, 1.0 / 250.0, 1.0 / 1500.0));
        let retained = projection * glam::Mat4::from_quat(light_rotation);
        let mut retained = retained;
        retained.w_axis.z = 0.5;
        let mut snapped = retained;
        snapped.w_axis.x += 8.0 / 2048.0;
        snapped.w_axis.y -= 8.0 / 2048.0;
        assert!(!depth_interval_outside(retained, snapped));

        let mut nearer = retained;
        nearer.z_axis.z *= 1.01;
        nearer.w_axis.z += 0.01;
        assert!(depth_interval_outside(retained, nearer));
    }

    #[test]
    fn retained_depth_interval_contains_candidate_depth_range() {
        let retained = glam::Mat4::IDENTITY;
        let mut inside = glam::Mat4::IDENTITY;
        inside.z_axis.z = 2.0;
        inside.w_axis.z = -0.5;
        assert!(!depth_interval_outside(retained, inside));
        assert!(!depth_interval_outside(retained, retained));

        let mut past_near = glam::Mat4::IDENTITY;
        past_near.w_axis.z = 0.1;
        assert!(depth_interval_outside(retained, past_near));

        let mut past_far = glam::Mat4::IDENTITY;
        past_far.w_axis.z = -0.1;
        assert!(!depth_interval_outside(retained, past_far));

        // A light turned within the threshold tilts the retained depth row: the
        // candidate's axis spans 0.25..0.75 in both, but its corners reach +-tilt.
        let mut tilted = glam::Mat4::IDENTITY;
        tilted.x_axis.z = 0.2;
        assert!(!depth_interval_outside(tilted, inside));
        tilted.x_axis.z = 0.3;
        assert!(depth_interval_outside(tilted, inside));
    }

    #[test]
    fn map_layout_changes_remain_refresh_key_changes() {
        let retained = key([1024, 1024], 4);
        assert_ne!(retained, key([2048, 1024], 4));
        assert_ne!(retained, key([1024, 1024], 3));
    }

    fn corners(low: f32, high: f32, near: f32, far: f32) -> [Vec3; 8] {
        [
            Vec3::new(low, low, near),
            Vec3::new(high, low, near),
            Vec3::new(high, high, near),
            Vec3::new(low, high, near),
            Vec3::new(low, low, far),
            Vec3::new(high, low, far),
            Vec3::new(high, high, far),
            Vec3::new(low, high, far),
        ]
    }
}
