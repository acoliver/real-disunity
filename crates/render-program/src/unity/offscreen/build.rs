//! The two ways to plan a frame: building it, which counts what it writes and names the record
//! that refused it, and checking it, which counts nothing.

use super::{
    AuthoredProducer, OffscreenError, OffscreenFrame, OffscreenOperations, OffscreenState,
    ProgramArena, ProgramRuntime, Refusal,
};

impl OffscreenState {
    /// Resolves and packs one frame into the typed operations that run it, in call order.
    ///
    /// Nothing is recorded and nothing is submitted. Call it while no frame is being recorded,
    /// so a render texture that changed can release its old storage at once. The render textures
    /// the operations write count as written from here on, since the host runs a frame it builds.
    ///
    /// # Errors
    /// Fails by name on a record that names something the frame or the state lacks, a pass or
    /// variant the shader has none of, a vertex channel the mesh lacks, a copy that does not fit
    /// and a format this renderer does not draw into. Nothing of the frame is kept. The
    /// [`Refusal`] also says which record of the frame caused it when the state met the error
    /// while planning one.
    pub fn build(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
    ) -> Result<OffscreenOperations, Refusal> {
        let (operations, written) = self.assemble(runtime, arena, frame, None)?;
        self.textures.mark_written(written);
        Ok(operations)
    }

    /// Builds a frame and freezes the native color screen's terminal writer path before appending
    /// its one staging readback.
    ///
    /// # Errors
    /// Fails like [`build`](Self::build), or when `screen` is not a copyable color texture with a
    /// verifiable packet-local clear/copy ancestry. A refused plan does not mark textures written.
    pub fn build_with_terminal(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
    ) -> Result<OffscreenOperations, Refusal> {
        self.build_terminal(runtime, arena, frame, screen, None)
            .map(|(operations, _)| operations)
    }

    /// Builds terminal work and records the selected original producer for later checked admission.
    ///
    /// # Errors
    /// Fails like [`build_with_terminal`](Self::build_with_terminal), without marking writes.
    pub fn build_with_terminal_producer(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
        selected: AuthoredProducer,
    ) -> Result<(OffscreenOperations, super::producer::ProducerObservation), Refusal> {
        let observation = super::producer::ProducerObservation::default();
        let result = self.build_terminal(
            runtime,
            arena,
            frame,
            screen,
            Some((selected, observation.clone())),
        )?;
        Ok((result.0, observation))
    }

    fn build_terminal(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
        selected: Option<(AuthoredProducer, super::producer::ProducerObservation)>,
    ) -> Result<
        (
            OffscreenOperations,
            Option<super::producer::ProducerObservation>,
        ),
        Refusal,
    > {
        if !frame.taps.is_empty() {
            return Err(OffscreenError::Unknown(
                "terminal observation requires ordinary work without eager taps".into(),
            )
            .into());
        }
        let (mut operations, written) = self.assemble(runtime, arena, frame, selected.clone())?;
        operations.freeze_terminal(screen)?;
        self.textures.mark_written(written);
        Ok((operations, selected.map(|(_, observation)| observation)))
    }

    /// Plans one frame as [`build`](Self::build) does and gives the operations up. The render
    /// textures the frame would write do not count as written, because nothing of this frame is
    /// run: a host builds the parts of a refused frame this way to find the one at fault, and the
    /// frame it then runs is the one that counts.
    ///
    /// # Errors
    /// The errors of [`build`](Self::build), without the record.
    pub fn check(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
    ) -> Result<(), OffscreenError> {
        self.assemble(runtime, arena, frame, None)
            .map(|_operations| ())
            .map_err(|refusal| refusal.error)
    }
}
