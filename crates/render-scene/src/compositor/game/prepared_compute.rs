//! Ordered compute dispatches for one game pass.
use super::compute::GameComputeSpec;
use super::registry::GameBuild;
use super::resources::GameResources;
use worldrunner_render_post::{FrameError, PassEntry, PrepareContext, PreparedAccess, ResourceRef};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{ComputeProgram, Import, ImportedDispatch};

#[cfg(test)]
#[path = "prepared_compute_tests.rs"]
mod tests;

/// A frame-lent import supplied by semantic at preparation time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchFrameImport {
    semantic: EngineSemantic,
    name: &'static str,
}

impl DispatchFrameImport {
    /// Names a semantic import that must be lent by each frame.
    pub fn new(name: &'static str) -> Self {
        Self {
            semantic: EngineSemantic::named(name),
            name,
        }
    }

    /// Returns the name used in preparation errors.
    pub fn name(&self) -> &'static str {
        self.name
    }
}

/// One invocation in a game's ordered compute pass.
#[derive(Clone, Debug)]
pub struct ComputeDispatch {
    program: usize,
    label: &'static str,
    groups: [u32; 3],
    reads: Vec<ResourceRef>,
    writes: Vec<ResourceRef>,
    imports: Vec<Import>,
    frame_imports: Vec<DispatchFrameImport>,
}

impl ComputeDispatch {
    /// Creates a dispatch using a program index and workgroup counts.
    pub fn new(program: usize, label: &'static str, groups: [u32; 3]) -> Self {
        Self {
            program,
            label,
            groups,
            reads: Vec::new(),
            writes: Vec::new(),
            imports: Vec::new(),
            frame_imports: Vec::new(),
        }
    }

    /// Declares resources read by this dispatch.
    #[must_use]
    pub fn reading(mut self, reads: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.reads.extend(reads);
        self
    }

    /// Declares subresources written by this dispatch.
    #[must_use]
    pub fn writing(mut self, writes: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.writes.extend(writes);
        self
    }

    /// Adds imports resolved when the sequence is prepared.
    #[must_use]
    pub fn importing(mut self, imports: impl IntoIterator<Item = Import>) -> Self {
        self.imports.extend(imports);
        self
    }

    /// Adds imports resolved from each frame before any dispatch is staged.
    #[must_use]
    pub fn importing_each_frame(
        mut self,
        imports: impl IntoIterator<Item = DispatchFrameImport>,
    ) -> Self {
        self.frame_imports.extend(imports);
        self
    }
}

/// Prepared dispatches for one compute pass, with persistent imports resolved for one generation.
pub struct GameComputeSequence {
    entry: PassEntry,
    spec: GameComputeSpec,
    programs: Vec<ComputeProgram>,
    dispatches: Vec<ComputeDispatch>,
    resources: GameResources,
}

impl GameComputeSequence {
    /// Checks dispatch order, derives writes and resolves target views.
    ///
    /// # Errors
    /// Returns a frame error for an invalid program, resource access or missing target view.
    pub fn new(
        build: &GameBuild<'_>,
        mut spec: GameComputeSpec,
        programs: Vec<ComputeProgram>,
        dispatches: Vec<ComputeDispatch>,
    ) -> Result<Self, FrameError> {
        Self::validate_programs(&dispatches, programs.len())?;
        Self::validate_order(&dispatches, &spec.reads, &spec.mip_reads)?;
        spec.writes = Self::derived_writes(&dispatches);
        for resource in &spec.writes {
            build.targets.view(*resource)?;
        }
        for dispatch in &dispatches {
            for resource in dispatch.reads.iter().chain(&dispatch.writes) {
                build.targets.view(*resource)?;
            }
        }
        Ok(Self {
            entry: spec.entry(),
            spec,
            programs,
            dispatches,
            resources: build.resources.clone(),
        })
    }

    /// Returns the pass entry owned by this sequence.
    pub fn entry(&self) -> PassEntry {
        self.entry
    }

    /// Returns the pass specification with writes derived from its dispatches.
    pub fn spec(&self) -> &GameComputeSpec {
        &self.spec
    }

    fn derived_writes(dispatches: &[ComputeDispatch]) -> Vec<ResourceRef> {
        let mut writes = Vec::new();
        for dispatch in dispatches {
            for &resource in &dispatch.writes {
                if !writes.contains(&resource) {
                    writes.push(resource);
                }
            }
        }
        writes
    }

    fn validate_order(
        dispatches: &[ComputeDispatch],
        whole_layer_reads: &[ResourceRef],
        mip_reads: &[ResourceRef],
    ) -> Result<(), FrameError> {
        let mut written = Vec::new();
        for dispatch in dispatches {
            for (index, &write) in dispatch.writes.iter().enumerate() {
                if dispatch.writes[..index].contains(&write) {
                    return Err(FrameError::AttachmentHazard(write));
                }
            }
            for &read in &dispatch.reads {
                if dispatch.writes.contains(&read) {
                    return Err(FrameError::AttachmentHazard(read));
                }
                if !written.contains(&read) && !external_read(whole_layer_reads, mip_reads, read) {
                    return Err(FrameError::MissingProducer(read));
                }
            }
            for &write in &dispatch.writes {
                if !written.contains(&write) {
                    written.push(write);
                }
            }
        }
        Ok(())
    }

    /// Prepares every dispatch before staging them in order.
    ///
    /// # Errors
    /// Returns a frame error when an import is missing, preparation fails or the frame refuses
    /// an access. Missing imports leave the frame without staged dispatches.
    pub fn prepare(
        &self,
        context: &mut PrepareContext<'_>,
        frame_imports: &[Import],
    ) -> Result<(), FrameError> {
        let mut prepared = Vec::with_capacity(self.dispatches.len());
        for dispatch in &self.dispatches {
            let imports = Self::resolve_imports(dispatch, frame_imports)?;
            let command = self
                .resources
                .runtime()
                .prepare_imported_dispatch(&ImportedDispatch {
                    program: &self.programs[dispatch.program],
                    bindings: &[],
                    imports: &imports,
                    groups: dispatch.groups,
                    owners: &[],
                })
                .map_err(|error| refusal(dispatch.label, &error.to_string()))?;
            prepared.push((dispatch, command));
        }
        for (dispatch, command) in prepared {
            context.record_in_compute_pass(
                self.entry,
                dispatch.label,
                PreparedAccess {
                    reads: &dispatch.reads,
                    writes: &dispatch.writes,
                },
                Box::new(command),
            )?;
        }
        Ok(())
    }

    fn resolve_imports(
        dispatch: &ComputeDispatch,
        frame_imports: &[Import],
    ) -> Result<Vec<Import>, FrameError> {
        let mut imports = dispatch.imports.clone();
        for expected in &dispatch.frame_imports {
            let Some(found) = frame_imports
                .iter()
                .find(|import| import.semantic == expected.semantic)
            else {
                return Err(refusal(
                    dispatch.label,
                    &format!("missing per-frame import {}", expected.name),
                ));
            };
            imports.push(found.clone());
        }
        Ok(imports)
    }

    fn validate_programs(dispatches: &[ComputeDispatch], count: usize) -> Result<(), FrameError> {
        for dispatch in dispatches {
            if dispatch.program >= count {
                return Err(refusal(
                    dispatch.label,
                    &format!(
                        "program {} is outside the {count} available programs",
                        dispatch.program
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn external_read(
    whole_layer_reads: &[ResourceRef],
    mip_reads: &[ResourceRef],
    resource: ResourceRef,
) -> bool {
    whole_layer_reads.iter().any(|read| {
        read.name == resource.name
            && read.version == resource.version
            && read.layer == resource.layer
    }) || mip_reads.iter().any(|read| {
        read.name == resource.name
            && read.version == resource.version
            && read.layer == resource.layer
            && read.mip == resource.mip
    })
}

fn refusal(label: &'static str, reason: &str) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "game compute sequence",
        reason: format!("dispatch {label}: {reason}"),
    }
}
