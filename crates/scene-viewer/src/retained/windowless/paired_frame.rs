use super::WindowlessRetained;
#[cfg(all(test, target_os = "linux"))]
use crate::ViewerError;

#[cfg(all(test, target_os = "linux"))]
#[path = "paired_frame/sequence.rs"]
mod sequence;

impl WindowlessRetained<'_> {
    /// Freeze the original renderer's cursor before arming the delivery witness.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn paired_next_frame(&mut self) -> Result<u64, ViewerError> {
        self.ensure_open()?;
        let (renderer, session) = self.paired_cursors();
        if renderer != session || renderer.checked_add(1).is_none() {
            return Err(ViewerError::Driver(
                "paired frame cursors disagree or overflow".into(),
            ));
        }
        Ok(renderer)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn paired_cursors(&mut self) -> (u64, u64) {
        let frame = self.session.frame;
        (
            self.with_renderer(|renderer| renderer.paired_next_frame()),
            frame,
        )
    }
}
