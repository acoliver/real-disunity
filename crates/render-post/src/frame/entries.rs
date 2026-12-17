//! The frozen order of feature declarations and native program work.

use std::borrow::Cow;

use crate::contracts::{CompiledOperations, ResourceRegistry, ResourceUse, TypedOperation};

use super::{FrameError, PassDeclaration, PassEntry, PassSlot};

/// An individually addressed item of the authored frame.
#[derive(Clone, Copy)]
pub enum AuthoredEntry<'a> {
    Feature(&'a PassDeclaration),
    /// The execution identity is independent of the operation's producer identity.
    Program {
        entry: PassEntry,
        operation: &'a TypedOperation,
    },
}

impl AuthoredEntry<'_> {
    pub const fn entry(self) -> PassEntry {
        match self {
            Self::Feature(pass) => pass.entry(),
            Self::Program { entry, .. } => entry,
        }
    }
}

/// Registry and final external reads of native work contributed to this frame. Imports retain
/// their actual backing identities, ranges, initial versions and leases.
#[derive(Clone, Copy)]
pub struct ProgramImports<'a> {
    pub registry: &'a ResourceRegistry,
    /// The admitted packet, when supplied, shares staging with entries borrowing its operations.
    pub original_packet: Option<&'a CompiledOperations>,
    pub final_reads: &'a [ResourceUse],
}

impl<'a> ProgramImports<'a> {
    /// Imports for a complete compiled packet, including its detached reads.
    pub fn from_packet(registry: &'a ResourceRegistry, packet: &'a CompiledOperations) -> Self {
        Self {
            registry,
            original_packet: Some(packet),
            final_reads: packet.trailing_reads(),
        }
    }
}

/// A single order. All representations compile and record through the same loops.
#[derive(Clone, Copy)]
pub enum FrameEntries<'a> {
    Declared(&'a [PassDeclaration]),
    Mixed {
        entries: &'a [AuthoredEntry<'a>],
        imports: ProgramImports<'a>,
    },
    /// Every operation of a compiled packet in packet order, followed by a borrowed pass slice.
    ProgramThenFeatures {
        packet: &'a CompiledOperations,
        registry: &'a ResourceRegistry,
        passes: &'a [PassDeclaration],
    },
}

#[cfg(test)]
thread_local! {
    static MIXED_PROJECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Per-encode feature declarations paired with the schedule that produced them.
/// Only the schedule carries program operations and their positions.
pub(crate) struct ProjectedEntries<'a> {
    schedule: FrameEntries<'a>,
    passes: Cow<'a, [PassDeclaration]>,
}

impl<'a> ProjectedEntries<'a> {
    pub(crate) const fn schedule(&self) -> FrameEntries<'a> {
        self.schedule
    }

    pub(crate) fn passes(&self) -> &[PassDeclaration] {
        &self.passes
    }
}

impl<'a> FrameEntries<'a> {
    #[cfg(test)]
    pub(crate) fn mixed_projection_count() -> usize {
        MIXED_PROJECTIONS.get()
    }

    pub(crate) fn project(self) -> ProjectedEntries<'a> {
        ProjectedEntries {
            schedule: self,
            passes: self.declared(),
        }
    }

    /// The feature passes in authored order, omitting program operations.
    pub fn declared(self) -> Cow<'a, [PassDeclaration]> {
        match self {
            Self::Declared(passes) | Self::ProgramThenFeatures { passes, .. } => {
                Cow::Borrowed(passes)
            }
            Self::Mixed { entries, .. } => {
                #[cfg(test)]
                MIXED_PROJECTIONS.set(MIXED_PROJECTIONS.get() + 1);
                Cow::Owned(
                    entries
                        .iter()
                        .filter_map(|entry| match entry {
                            AuthoredEntry::Feature(pass) => Some((*pass).clone()),
                            AuthoredEntry::Program { .. } => None,
                        })
                        .collect(),
                )
            }
        }
    }

    pub fn ordered(self) -> impl Iterator<Item = AuthoredEntry<'a>> {
        let (operations, passes, mixed) = match self {
            Self::Declared(passes) => (&[][..], passes, &[][..]),
            Self::Mixed { entries, .. } => (&[][..], &[][..], entries),
            Self::ProgramThenFeatures { packet, passes, .. } => {
                (packet.operations(), passes, &[][..])
            }
        };
        operations
            .iter()
            .enumerate()
            .map(|(index, operation)| AuthoredEntry::Program {
                entry: PassEntry::nth(
                    PassSlot::GameProgram,
                    u32::try_from(index).expect("bounded operations"),
                ),
                operation,
            })
            .chain(passes.iter().map(AuthoredEntry::Feature))
            .chain(mixed.iter().copied())
    }

    pub(crate) fn program_imports(self) -> Option<ProgramImports<'a>> {
        match self {
            Self::Declared(_) => None,
            Self::Mixed { imports, .. } => Some(imports),
            Self::ProgramThenFeatures {
                registry, packet, ..
            } => Some(ProgramImports::from_packet(registry, packet)),
        }
    }

    pub(crate) fn validate_identities(self) -> Result<(), FrameError> {
        match self {
            Self::Declared(_) => Ok(()),
            Self::Mixed { entries, .. } => validate_authored_identities(entries.iter().copied()),
            Self::ProgramThenFeatures { packet, passes, .. } => {
                // Consecutive GameProgram ordinals are unique, and features cannot use that slot.
                if let Some(last) = packet.operations().len().checked_sub(1) {
                    u32::try_from(last).expect("bounded operations");
                }
                validate_authored_identities(passes.iter().map(AuthoredEntry::Feature))
            }
        }
    }
}

fn validate_authored_identities<'a>(
    entries: impl ExactSizeIterator<Item = AuthoredEntry<'a>>,
) -> Result<(), FrameError> {
    let mut ids = crate::plan_hash::set_with_capacity(entries.len());
    for work in entries {
        let entry = work.entry();
        if (entry.slot() == PassSlot::GameProgram) != matches!(work, AuthoredEntry::Program { .. })
        {
            return Err(FrameError::AttachmentContract(entry));
        }
        if !ids.insert(entry) {
            return Err(FrameError::DuplicatePass(entry));
        }
    }
    Ok(())
}

/// An ordered program-only segment recorded into one caller-owned encoder.
#[derive(Clone, Copy)]
pub struct ProgramSegment<'a> {
    entries: &'a [AuthoredEntry<'a>],
    imports: ProgramImports<'a>,
}

impl<'a> ProgramSegment<'a> {
    pub fn new(
        entries: &'a [AuthoredEntry<'a>],
        imports: ProgramImports<'a>,
    ) -> Result<Self, FrameError> {
        let schedule = FrameEntries::Mixed { entries, imports };
        schedule.validate_identities()?;
        if entries
            .iter()
            .any(|entry| !matches!(entry, AuthoredEntry::Program { .. }))
        {
            return Err(FrameError::UnsupportedEffect(
                "feature declarations in a program segment",
            ));
        }
        Ok(Self { entries, imports })
    }

    pub(crate) const fn schedule(self) -> FrameEntries<'a> {
        FrameEntries::Mixed {
            entries: self.entries,
            imports: self.imports,
        }
    }
}
