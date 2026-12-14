//! Producer-owned revisions. The wire encoder does not inspect section content to decide Same.
use super::{ComputeBufferId, Frame, GraphicsSnapshot, MaterialId, World, WorldError};

#[derive(Clone, Copy)]
pub(super) enum Group {
    Cameras,
    Lights,
    Renderers,
    Materials,
    Textures,
    ComputeShaders,
    ComputeBuffers,
    Globals,
    Environment,
    Batches,
    Lists,
    PerTake,
}

const GROUPS: usize = Group::PerTake as usize + 1;

/// Section revisions from a single world's take stream.
#[derive(Clone, Copy, Debug)]
pub struct SectionRevisions([u64; GROUPS]);

impl SectionRevisions {
    pub(crate) const fn for_tag(&self, tag: [u8; 4]) -> u64 {
        let group = match &tag {
            b"CAMR" => Group::Cameras,
            b"LGHT" => Group::Lights,
            b"REND" | b"GMSH" | b"MESH" | b"CNVS" => Group::Renderers,
            b"MATL" | b"SHDR" => Group::Materials,
            b"RTEX" => Group::Textures,
            b"CSHD" => Group::ComputeShaders,
            b"CBUF" => Group::ComputeBuffers,
            b"GLOB" => Group::Globals,
            b"ENVR" => Group::Environment,
            b"BATC" | b"BFLG" | b"BLST" | b"BLYR" | b"BSPL" => Group::Batches,
            b"LIST" => Group::Lists,
            b"DEPS" => return 1,
            _ => Group::PerTake,
        };
        self.0[group as usize]
    }
}

/// A snapshot and its content revisions, frozen together.
#[derive(Debug)]
pub struct RevisionedSnapshot {
    pub snapshot: GraphicsSnapshot,
    pub revisions: SectionRevisions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TakeMode {
    Staging,
    Work,
    Idle,
}

#[derive(Clone)]
pub(in crate::graphics) struct SnapshotRevisions {
    clock: u64,
    sections: SectionRevisions,
    // Staging bypasses retention. Both transitions must invalidate the cached view.
    mode: TakeMode,
    had_copies: bool,
    had_retired: bool,
    had_batches: bool,
    had_lists: bool,
    idle_global_generation: Option<u64>,
    idle_compute_buffer_keys: Vec<(ComputeBufferId, u64)>,
    presentation: Vec<(MaterialId, u64)>,
    presentation_shader_revision: u64,
}

impl SnapshotRevisions {
    pub(in crate::graphics) const fn new() -> Self {
        Self {
            clock: 0,
            sections: SectionRevisions([0; GROUPS]),
            mode: TakeMode::Idle,
            had_copies: false,
            had_retired: false,
            had_batches: false,
            had_lists: false,
            idle_global_generation: None,
            idle_compute_buffer_keys: Vec::new(),
            presentation: Vec::new(),
            presentation_shader_revision: 0,
        }
    }

    pub(super) fn begin(&mut self, frame: &Frame, staging: bool) {
        self.clock += 1;
        let mode = if staging {
            TakeMode::Staging
        } else if frame.work.is_empty() {
            TakeMode::Idle
        } else {
            TakeMode::Work
        };
        if staging || self.mode != mode {
            // No-work takes omit scene sections, even when their producer retains the data.
            self.invalidate();
        }
        self.mode = mode;
        let copies = !frame.copies.is_empty();
        if copies || self.had_copies {
            self.changed(Group::Materials);
        }
        self.had_copies = copies;
        let retired = !frame.retired.is_empty();
        if retired || self.had_retired {
            self.changed(Group::Textures);
        }
        self.had_retired = retired;
        let batches = frame
            .work
            .iter()
            .any(|work| matches!(work, super::OffscreenWork::DrawMeshBatch { .. }));
        if batches || self.had_batches {
            self.changed(Group::Batches);
        }
        self.had_batches = batches;
        let lists = frame.work.iter().any(|work| {
            matches!(
                work,
                super::OffscreenWork::CreateRendererList { .. }
                    | super::OffscreenWork::DrawRendererList { .. }
            )
        });
        if lists || self.had_lists {
            self.changed(Group::Lists);
        }
        self.had_lists = lists;
        if !frame.work.is_empty() {
            // Clearing globals can change the replay start without changing its generation.
            self.changed(Group::Globals);
            self.changed(Group::ComputeBuffers);
            self.changed(Group::PerTake);
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.sections.0.fill(self.clock);
    }

    pub(super) fn changed(&mut self, group: Group) {
        self.sections.0[group as usize] = self.clock;
    }

    fn idle_globals(&mut self, snapshot: &GraphicsSnapshot) {
        if self.mode != TakeMode::Idle {
            return;
        }
        let generation = snapshot.global.as_ref().map(|state| state.generation);
        if self.idle_global_generation != generation {
            self.changed(Group::Globals);
            self.idle_global_generation = generation;
        }
    }

    fn idle_compute_buffers(&mut self, snapshot: &GraphicsSnapshot) {
        if self.mode != TakeMode::Idle {
            return;
        }
        // Presentation selects the final map; buffers can change without a material edit.
        let keys = snapshot
            .compute_buffers
            .iter()
            .map(|(&id, buffer)| (id, buffer.generation));
        if self
            .idle_compute_buffer_keys
            .iter()
            .copied()
            .ne(keys.clone())
        {
            self.idle_compute_buffer_keys.clear();
            self.idle_compute_buffer_keys.extend(keys);
            self.changed(Group::ComputeBuffers);
        }
    }

    fn presentation(&mut self, mut key: Vec<(MaterialId, u64)>, shader_revision: u64) {
        key.sort_unstable();
        key.dedup();
        if self.presentation != key
            || (!key.is_empty() && self.presentation_shader_revision != shader_revision)
        {
            self.changed(Group::Materials);
        }
        // An idle presentation takes the live environment, outside ResourceSections retention.
        if self.mode == TakeMode::Idle && (!key.is_empty() || !self.presentation.is_empty()) {
            self.changed(Group::Environment);
        }
        self.presentation = key;
        self.presentation_shader_revision = shader_revision;
    }
}

impl GraphicsSnapshot {
    /// Takes the frame and adds materials needed by presentation draws before freezing its
    /// revisions. Use the revisions only with takes from the same world and stream.
    ///
    /// # Errors
    /// As [`Self::take`].
    pub fn take_revisioned(
        world: &mut World,
        ids: impl IntoIterator<Item = MaterialId>,
    ) -> Result<RevisionedSnapshot, WorldError> {
        let mut key = Vec::new();
        let snapshot = Self::take_tracking_materials(world, ids, |id, generation| {
            key.push((id, generation));
        })?;
        let shader_revision = world.graphics.shader_revision;
        let revisions = &mut world.graphics.snapshot_revisions;
        revisions.presentation(key, shader_revision);
        revisions.idle_globals(&snapshot);
        revisions.idle_compute_buffers(&snapshot);
        Ok(RevisionedSnapshot {
            snapshot,
            revisions: revisions.sections,
        })
    }
}
