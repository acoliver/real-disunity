use super::FrameError;
use crate::frame::FrameUniform;
use crate::object::InstanceGroup;
use crate::object::prepared::GameProgramError;
use std::sync::Arc;
use worldrunner_render_gpu::submission::{Publications, TransactionError};
use worldrunner_render_plan::SkinPoseHandle;

pub(super) struct PoseStarts<'a> {
    starts: &'a [crate::skinning::PoseRange],
}

impl<'a> PoseStarts<'a> {
    pub(super) fn new(starts: &'a [crate::skinning::PoseRange]) -> Self {
        Self { starts }
    }
}

impl DeclaredPoseLookup for PoseStarts<'_> {
    fn current_start(&self, handle: SkinPoseHandle) -> Option<u32> {
        usize::try_from(handle.raw())
            .ok()
            .and_then(|index| self.starts.get(index))
            .map(|pose| pose.current)
    }
}

/// The pose table's current palette start for one resident skin pose.
pub trait DeclaredPoseLookup: Send + Sync {
    /// Finds a pose's current palette start in joint entries.
    fn current_start(&self, handle: SkinPoseHandle) -> Option<u32>;
}

/// Camera and current resident poses used to select one deferred G-buffer frame.
pub struct DeclaredFrameView<'a> {
    /// The exact active frame camera, including its unjittered selection projection.
    pub camera: &'a FrameUniform,
    /// Exact animation time selected for this frame, before shader-millisecond quantization.
    pub animation_time: std::time::Duration,
    /// Current resident pose lookup, indexed by scene pose handle.
    pub poses: &'a dyn DeclaredPoseLookup,
}

/// Constants owned by one declared format and program choice.
#[derive(Clone, Debug, PartialEq)]
pub struct DeclaredChoiceConstants {
    /// Declared vertex format.
    pub format: u16,
    /// Program choice within the format.
    pub choice: u16,
    /// Immutable scene-constant bytes for this choice.
    pub scene: Arc<[u8]>,
    /// Immutable frame-constant bytes for this choice.
    pub frame: Arc<[u8]>,
}

impl DeclaredChoiceConstants {
    /// The index of the frame-constant block that `scene` fills.
    pub const SCENE_BLOCK: u32 = 0;
    /// The index of the frame-constant block that `frame` fills.
    pub const FRAME_BLOCK: u32 = 1;

    /// Both fields with the block each one fills. A field is empty when its program does not
    /// declare the block.
    pub(crate) fn blocks(&self) -> [(u32, &Arc<[u8]>); 2] {
        [
            (Self::SCENE_BLOCK, &self.scene),
            (Self::FRAME_BLOCK, &self.frame),
        ]
    }
}

/// The complete ordered group selection and constants for one camera frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DeclaredFrame {
    /// Flat active group list in draw order. An empty list clears prior active groups.
    pub groups: Vec<InstanceGroup>,
    /// Scene and frame constants keyed by declared format and program choice.
    pub constants: Vec<DeclaredChoiceConstants>,
}

/// Produces declared G-buffer groups from the active camera and resident pose lookup.
pub trait DeclaredFrameSource: Send + Sync {
    /// Selects all data needed by one G-buffer frame without recording GPU commands.
    fn select(&self, view: &DeclaredFrameView<'_>) -> Result<DeclaredFrame, FrameError>;
}

#[derive(Clone)]
pub(super) struct Source(pub(super) Arc<dyn DeclaredFrameSource>);

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeclaredFrameSource")
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Source {}

impl super::Deferred {
    /// Publishes the installed selection. An unchanged one keeps the frame already published.
    pub(super) fn publish_selected_frame(&self, selected: DeclaredFrame) {
        let mut current = self.selected_frame.write();
        if current.as_deref() != Some(&selected) {
            *current = Some(Arc::new(selected));
        }
    }
}

pub(super) fn selection_error(error: &FrameError) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "deferred declared groups",
        reason: error.to_string(),
    }
}

impl crate::draw::SceneGpu {
    pub(crate) fn select_declared_frame(
        &mut self,
        camera: &FrameUniform,
    ) -> Result<(), FrameError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        let ranges = self.instances.skin.pose_ranges();
        let poses = PoseStarts::new(&ranges);
        let Some(selected) = deferred.select_groups(camera, &poses)? else {
            return Ok(());
        };
        let programs =
            self.declared_programs
                .as_ref()
                .ok_or_else(|| FrameError::FeaturePreparation {
                    feature: "declared instance groups",
                    reason: "selected groups require installed game programs".into(),
                })?;
        let refused = |error: GameProgramError| FrameError::FeaturePreparation {
            feature: "declared instance groups",
            reason: error.to_string(),
        };
        let transaction = Publications::current()
            .ok_or(FrameError::Transaction(TransactionError::Missing))?
            .transaction_id();
        self.objects
            .check_constants(&selected.groups, &selected.constants)
            .map_err(refused)?;
        self.objects
            .install_selected_groups(programs, &selected.groups, &self.device, &self.census)
            .map_err(refused)?;
        self.objects
            .select_constants(transaction, &selected.constants);
        deferred.publish_selected_frame(selected);
        Ok(())
    }

    /// The frame the route's source selected last, once its groups were installed.
    pub fn selected_declared_frame(&self) -> Option<Arc<DeclaredFrame>> {
        self.deferred.as_ref()?.selected_frame()
    }

    /// Whether the route selects its groups and constants from a frame source.
    pub(in crate::draw) fn has_frame_source(&self) -> bool {
        self.deferred
            .as_ref()
            .is_some_and(|deferred| deferred.route.has_group_source())
    }

    /// Whether this scene has a registered deferred G-buffer route.
    pub fn has_deferred_route(&self) -> bool {
        self.deferred.is_some()
    }
}
