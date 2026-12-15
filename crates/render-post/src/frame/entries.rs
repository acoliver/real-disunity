//! The frozen order of feature declarations and native program work.

use std::borrow::Cow;

use crate::contracts::{ResourceRegistry, ResourceUse, TypedOperation};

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
    pub original_packet: Option<&'a crate::contracts::CompiledOperations>,
    pub final_reads: &'a [ResourceUse],
}

/// A single order. The declaration-only representation borrows stock planners' existing slice
/// directly; both representations compile and record through the same loops.
#[derive(Clone, Copy)]
pub enum FrameEntries<'a> {
    Declared(&'a [PassDeclaration]),
    Mixed {
        entries: &'a [AuthoredEntry<'a>],
        imports: ProgramImports<'a>,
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
            Self::Declared(passes) => Cow::Borrowed(passes),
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
        let (declared, mixed) = match self {
            Self::Declared(declared) => (declared, &[][..]),
            Self::Mixed { entries, .. } => (&[][..], entries),
        };
        declared
            .iter()
            .map(AuthoredEntry::Feature)
            .chain(mixed.iter().copied())
    }

    pub(crate) fn validate_identities(self) -> Result<(), FrameError> {
        let Self::Mixed { entries, .. } = self else {
            return Ok(());
        };
        let mut ids = crate::plan_hash::set_with_capacity(entries.len());
        for work in entries {
            let entry = work.entry();
            if (entry.slot() == PassSlot::GameProgram)
                != matches!(work, AuthoredEntry::Program { .. })
            {
                return Err(FrameError::AttachmentContract(entry));
            }
            if !ids.insert(entry) {
                return Err(FrameError::DuplicatePass(entry));
            }
        }
        Ok(())
    }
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
