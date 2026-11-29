//! The passes and attachment views of a frame, as the contributors that plan it see them.
use worldrunner_render_post::{AttachmentView, PassDeclaration};

/// The passes and views of a frame being planned, which each contributor adds its own to.
pub(crate) struct PassPlanMut<'a> {
    pub passes: &'a mut Vec<PassDeclaration>,
    pub views: &'a mut Vec<AttachmentView>,
}

impl<'a> PassPlanMut<'a> {
    pub(crate) fn new(
        passes: &'a mut Vec<PassDeclaration>,
        views: &'a mut Vec<AttachmentView>,
    ) -> Self {
        Self { passes, views }
    }
}

/// The passes and views of a planned frame, read without changing them.
#[derive(Clone, Copy)]
pub(crate) struct PassPlan<'a> {
    pub passes: &'a [PassDeclaration],
    pub views: &'a [AttachmentView],
}
