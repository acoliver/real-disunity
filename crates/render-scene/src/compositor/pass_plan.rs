//! The passes and attachment views of a frame, as the contributors that plan it see them.
use std::cell::OnceCell;
use worldrunner_render_post::{AttachmentView, FrameError, PassDeclaration, PassEntry, PassSlot};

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
pub struct PassPlan<'a> {
    pub passes: &'a [PassDeclaration],
    pub views: &'a [AttachmentView],
}

/// Scene attachment selection shared by effects, independent of authored pass order.
/// The frame does not inspect the passes until an effect requests a source.
pub(crate) struct OpaqueRouting<'a> {
    pub passes: &'a [PassDeclaration],
    pub mesh_alpha: Option<bool>,
    selected: OnceCell<OpaqueSource<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) struct OpaqueSource<'a> {
    pub pass: &'a PassDeclaration,
    pub mesh_alpha: bool,
}

impl<'a> OpaqueRouting<'a> {
    pub(crate) const fn new(passes: &'a [PassDeclaration], mesh_alpha: Option<bool>) -> Self {
        Self {
            passes,
            mesh_alpha,
            selected: OnceCell::new(),
        }
    }

    pub(crate) fn select(&self) -> Result<OpaqueSource<'a>, FrameError> {
        if let Some(&selected) = self.selected.get() {
            return Ok(selected);
        }
        let source = self.resolve()?;
        let _ = self.selected.set(source);
        Ok(source)
    }

    // Only a lone custom opaque can stand in for the stock entry, and stock mesh
    // alpha always requires its matching Opaque#0.
    fn scene_opaque(&self, mesh_alpha: bool) -> Option<&'a PassDeclaration> {
        let mut opaque = self
            .passes
            .iter()
            .filter(|pass| pass.slot == PassSlot::Opaque);
        let first = opaque.next()?;
        if first.occurrence == 0 {
            return Some(first);
        }
        let mut rest = opaque.peekable();
        if !mesh_alpha && rest.peek().is_none() {
            return Some(first);
        }
        rest.find(|pass| pass.occurrence == 0)
    }

    fn resolve(&self) -> Result<OpaqueSource<'a>, FrameError> {
        let stock = PassEntry::STOCK_MESH_ALPHA;
        let alpha = if self.mesh_alpha == Some(false) {
            None
        } else {
            #[cfg(test)]
            if self.mesh_alpha.is_none() {
                crate::blend_work_tests::PASS_SCANS.with(|n| n.set(n.get() + 1));
            }
            self.passes.iter().find(|pass| pass.entry() == stock)
        };
        if self.mesh_alpha == Some(true) && alpha.is_none() {
            return Err(FrameError::MissingPass(stock));
        }
        let opaque = PassEntry::new(PassSlot::Opaque);
        let pass = self
            .scene_opaque(alpha.is_some())
            .ok_or(FrameError::MissingPass(opaque))?;
        if let Some(alpha) = alpha {
            let targets = |pass: &PassDeclaration| {
                (
                    pass.color.as_ref().map(|color| color.resource),
                    pass.depth.as_ref().map(|depth| depth.resource),
                )
            };
            if targets(pass) != targets(alpha) {
                return Err(FrameError::AttachmentContract(opaque));
            }
        }
        Ok(OpaqueSource {
            pass,
            mesh_alpha: alpha.is_some(),
        })
    }
}

#[cfg(test)]
#[path = "pass_plan_tests.rs"]
mod tests;
