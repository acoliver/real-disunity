//! Current and previous camera data for temporal accumulation.
//!
//! # Where this data lives
//!
//! Every scene shader reads the 336-byte [`FrameUniform`](super::FrameUniform) block.
//! Temporal history uses a separate binding rather than extending that shared frame block. [`TemporalView`] has its own 176-byte block, [`TemporalView::to_bytes`],
//! which only a temporal resolve binds. With jitter off the scene block is unchanged byte for
//! byte; with jitter on only its first sixty-four bytes differ, because the clip-from-scene
//! matrix carries the sub-pixel offset.
//!
//! # Pass policy
//!
//! The jittered matrix is the one the GPU rasterizes with, so every pass that reads
//! [`FrameUniform::view_projection`](super::FrameUniform::view_projection) agrees on where a
//! pixel is:
//!
//! | Pass | Matrix |
//! | --- | --- |
//! | Forward, terrain, instanced and clutter, foliage, impostors, cards | jittered |
//! | Sky, sky meshes and camera rays | jittered |
//! | Depth and normal prepass, SSAO and SSR reconstruction | jittered |
//! | Water surfaces and their opaque snapshots | jittered |
//! | Decals | jittered |
//! | Shadow cascade fitting and shadow casters | unjittered, light-space matrices |
//! | CPU culling, level of detail, streaming and decal selection | unjittered |
//!
//! CPU selection reads [`FrameUniform::selection_view_projection`](super::FrameUniform::selection_view_projection)
//! so that chunks, instances and decals do not change from one frame to the next because of a
//! sub-pixel offset.

use super::FrameUniform;
use glam::{Mat4, Vec3};

/// Size in bytes of the block [`TemporalView::to_bytes`] encodes.
pub const TEMPORAL_UNIFORM_BYTES: usize = 176;

/// Size in bytes of the block [`FrameUniform::previous_frame_bytes`] encodes.
pub const PREVIOUS_FRAME_BYTES: usize = 80;

/// The camera of the frame being drawn and of the last frame that was published.
///
/// Present on a [`FrameUniform`](super::FrameUniform) only while projection jitter is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemporalView {
    /// Unjittered viewer view before raster retargeting, used when a frame is prepared again.
    pub scene_view: crate::view::SceneView,
    /// Clip-from-scene transform without jitter, the one the resolve reprojects with.
    pub unjittered_view_projection: Mat4,
    /// Unjittered clip-from-scene transform of the previous published frame.
    ///
    /// Equal to the current matrix when [`history_valid`](Self::history_valid) is false, so
    /// a reprojection through it is the identity rather than a stale lookup.
    pub previous_view_projection: Mat4,
    /// Sub-pixel offset applied to this frame's projection, in internal raster pixels, +y down.
    pub jitter_pixels: [f32; 2],
    /// Offset applied to the previous published frame. Equal to the current one without history.
    pub previous_jitter_pixels: [f32; 2],
    /// False for the first frame and after a camera cut, resize, jitter change or reset.
    pub history_valid: bool,
    /// Animation clock of the previous published frame, in the milliseconds of
    /// [`FrameUniform::animation_time_milliseconds`](super::FrameUniform::animation_time_milliseconds).
    /// Equal to the current clock without history. A frame whose clock is earlier than the
    /// previous frame's discards the history instead, so this never exceeds the current clock.
    pub previous_animation_time_ms: u32,
    /// Camera position of the previous published frame in scene meters, for camera-dependent
    /// geometry such as billboards. Equal to the current position without history.
    pub previous_camera_position: Vec3,
}

impl TemporalView {
    /// Encodes the block for a temporal resolve.
    ///
    /// Bytes `0..64` are the unjittered matrix and `64..128` the previous one, both column-major.
    /// Bytes `128..144` hold `vec4(jitter, previous_jitter)` in pixels. Bytes `144..160` hold
    /// `vec4(history_valid, 0, 0, 0)` with `history_valid` as 1.0 or 0.0. Bytes `160..176` hold
    /// `vec4(previous_camera_position, previous_animation_time_ms)`, where the last lane is the
    /// raw `u32` bits (read it with `bitcast<u32>`), the same convention as the scene block.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; TEMPORAL_UNIFORM_BYTES] {
        let mut lanes = Vec::with_capacity(TEMPORAL_UNIFORM_BYTES / 4);
        lanes.extend(self.unjittered_view_projection.to_cols_array());
        lanes.extend(self.previous_view_projection.to_cols_array());
        lanes.extend(self.jitter_pixels);
        lanes.extend(self.previous_jitter_pixels);
        lanes.extend([f32::from(u8::from(self.history_valid)), 0.0, 0.0, 0.0]);
        lanes.extend(self.previous_camera_position.to_array());
        lanes.push(f32::from_bits(self.previous_animation_time_ms));
        let mut bytes = [0u8; TEMPORAL_UNIFORM_BYTES];
        for (chunk, lane) in bytes.chunks_exact_mut(4).zip(lanes) {
            chunk.copy_from_slice(&lane.to_le_bytes());
        }
        bytes
    }
}

impl FrameUniform {
    /// Encodes the previous-frame block that scene shaders read at `@group(0) @binding(6)`.
    ///
    /// Bytes `0..64` are the previous unjittered clip-from-scene matrix, column-major. Bytes
    /// `64..80` hold `vec4(previous_camera_position, previous_animation_time_ms)`, the last lane
    /// being the raw `u32` bits (read it with `bitcast<u32>`), as in the scene block.
    ///
    /// Without a [`TemporalView`] the block carries this frame's own unjittered matrix, camera
    /// and clock, so a shader that evaluates the previous frame sees no change.
    #[must_use]
    pub fn previous_frame_bytes(&self) -> [u8; PREVIOUS_FRAME_BYTES] {
        let (matrix, camera, time) = self.temporal.map_or(
            (
                self.view_projection,
                self.camera_position,
                self.animation_time_milliseconds,
            ),
            |view| {
                (
                    view.previous_view_projection,
                    view.previous_camera_position,
                    view.previous_animation_time_ms,
                )
            },
        );
        let mut lanes = Vec::with_capacity(PREVIOUS_FRAME_BYTES / 4);
        lanes.extend(matrix.to_cols_array());
        lanes.extend(camera.to_array());
        lanes.push(f32::from_bits(time));
        let mut bytes = [0u8; PREVIOUS_FRAME_BYTES];
        for (chunk, lane) in bytes.chunks_exact_mut(4).zip(lanes) {
            chunk.copy_from_slice(&lane.to_le_bytes());
        }
        bytes
    }
}
