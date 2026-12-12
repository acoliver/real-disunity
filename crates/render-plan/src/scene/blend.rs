use std::cmp::Ordering;

use glam::Vec3;

/// How a lit surface contributes to the linear scene colour target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SceneBlendKind {
    /// Source RGB is weighted by alpha in the blend unit and composited over the destination.
    Straight,
    /// The shader weights lit RGB by alpha before compositing it over the destination.
    /// Authored material colours stay straight.
    Premultiplied,
    /// Adds source RGB weighted by alpha and leaves destination alpha unchanged.
    Additive,
}

/// Policy for a blended scene material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneBlend {
    pub kind: SceneBlendKind,
    /// Whether to update forward depth. Blends never enter the depth/normal prepass.
    pub depth_write: bool,
    /// Allows solid geometric coverage in the directional shadow map for casting objects.
    pub cast_shadows: bool,
}

impl SceneBlend {
    /// Creates a blend without depth writes or shadow casting.
    pub const fn new(kind: SceneBlendKind) -> Self {
        Self {
            kind,
            depth_write: false,
            cast_shadows: false,
        }
    }
}

/// Orders object bounds centres far to near along the camera's forward axis.
/// Equal depths use ascending object identity.
#[derive(Clone, Copy, Debug)]
pub struct SceneBlendSortKey {
    depth: f32,
    object_id: u64,
}

impl SceneBlendSortKey {
    /// `center` and `eye` use the same world units; `forward` points into the view.
    pub fn new(center: Vec3, eye: Vec3, forward: Vec3, object_id: u64) -> Self {
        Self {
            depth: (center - eye).dot(forward) + 0.0,
            object_id,
        }
    }
}

impl Ord for SceneBlendSortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .depth
            .total_cmp(&self.depth)
            .then_with(|| self.object_id.cmp(&other.object_id))
    }
}

impl PartialOrd for SceneBlendSortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SceneBlendSortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SceneBlendSortKey {}
