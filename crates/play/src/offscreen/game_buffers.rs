//! GPU game buffers shared by the frame and synchronous flush paths.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use worldrunner_render_program::runtime::{BufferHandle, ProgramRuntime};
use worldrunner_world_simulation::graphics::{ComputeBufferId, GraphicsSnapshot, OffscreenWork};

// Keep allocations across brief gaps in the recorded work, without pinning buffers from an
// inactive view. An update here is one snapshot offered to Play, by either path.
const IDLE_UPDATES: u64 = 3;
const LABEL: &str = "compute buffer";

struct Held {
    handle: BufferHandle,
    capacity: usize,
    // None when a dispatch may have changed the bytes without a corresponding snapshot write.
    generation: Option<u64>,
    last_used: u64,
}

#[derive(Default)]
pub(super) struct GpuBuffers {
    held: BTreeMap<ComputeBufferId, Held>,
    update: u64,
    dispatched: BTreeSet<ComputeBufferId>,
    pub(super) constants: Vec<BufferHandle>,
    #[cfg(test)]
    pub(super) uploads: [usize; 2],
    /// The buffers and bytes the last flush staged for readback.
    #[cfg(test)]
    pub(super) readbacks: [usize; 2],
}

#[derive(Default)]
pub(super) struct MaterialBuffers {
    pub(super) handles: BTreeMap<ComputeBufferId, BufferHandle>,
    pub(super) refused: usize,
}

impl GpuBuffers {
    fn begin_update(&mut self, runtime: &mut ProgramRuntime) {
        self.update += 1;
        self.dispatched.clear();
        self.release_constants(runtime);
        self.held.retain(|_, held| {
            self.update - held.last_used <= IDLE_UPDATES
                || runtime.release_buffer(held.handle).is_err()
        });
    }

    /// The snapshot includes only referenced buffers, so a missing ID is known dead when work
    /// still names it. IDs that are no longer named are reclaimed by the idle limit instead.
    fn retire_destroyed(&mut self, runtime: &mut ProgramRuntime, id: ComputeBufferId) {
        if let Entry::Occupied(held) = self.held.entry(id)
            && runtime.release_buffer(held.get().handle).is_ok()
        {
            held.remove();
        }
    }

    /// Starts an update and uploads the buffers named by materials and DOTS batches before
    /// adapting the work. A dispatch and a draw that name the same ID share the same buffer.
    pub(super) fn upload_material_buffers(
        &mut self,
        runtime: &mut ProgramRuntime,
        snapshot: &GraphicsSnapshot,
    ) -> MaterialBuffers {
        self.begin_update(runtime);
        #[cfg(test)]
        {
            self.uploads = [0; 2];
            self.readbacks = [0; 2];
        }
        let mut found = MaterialBuffers::default();
        let materials = snapshot
            .materials
            .values()
            .flat_map(|material| material.buffers.iter().map(|(_, id)| *id));
        let batches = snapshot.work.iter().filter_map(|work| match work {
            OffscreenWork::DrawMeshBatch { batch, .. } => Some(batch.buffer),
            OffscreenWork::DrawMeshIndirect { args, .. } => Some(*args),
            _ => None,
        });
        for id in materials.chain(batches) {
            if found.handles.contains_key(&id) {
                continue;
            }
            match self.upload(runtime, snapshot, id, false) {
                Ok(handle) => {
                    found.handles.insert(id, handle);
                }
                Err("StaleBuffer") => {}
                Err(_) => found.refused += 1,
            }
        }
        found
    }

    fn upload(
        &mut self,
        runtime: &mut ProgramRuntime,
        snapshot: &GraphicsSnapshot,
        id: ComputeBufferId,
        writable: bool,
    ) -> Result<BufferHandle, &'static str> {
        let Some(buffer) = snapshot.compute_buffers.get(&id) else {
            self.retire_destroyed(runtime, id);
            return Err("StaleBuffer");
        };
        if let Entry::Occupied(mut entry) = self.held.entry(id) {
            let held = entry.get_mut();
            if buffer.contents.len() <= held.capacity {
                // All work in this update sees earlier dispatch writes, even if the snapshot
                // still has the original CPU bytes. Only the next update reconciles them.
                if held.last_used != self.update && held.generation != Some(buffer.generation) {
                    runtime
                        .overwrite_buffer(held.handle, &buffer.contents)
                        .map_err(|_| "BufferUpload")?;
                    #[cfg(test)]
                    {
                        self.uploads[1] += 1;
                    }
                    held.generation = Some(buffer.generation);
                }
                held.last_used = self.update;
                if writable {
                    // Even a partially submitted flush may have written this buffer. If the
                    // readback fails or differs from the snapshot, the next update must start
                    // from authoritative CPU bytes.
                    held.generation = None;
                }
                return Ok(held.handle);
            }
            // Runtime retirement keeps the allocation until the completion watermark covers
            // work already submitted. Retire before admitting the replacement against budget.
            runtime
                .release_buffer(held.handle)
                .map_err(|_| "BufferUpload")?;
            entry.remove();
        }
        let handle = runtime
            .create_buffer(LABEL, &buffer.contents)
            .map_err(|_| "BufferUpload")?;
        #[cfg(test)]
        {
            self.uploads[0] += 1;
        }
        self.held.insert(
            id,
            Held {
                handle,
                capacity: buffer.contents.len(),
                generation: (!writable).then_some(buffer.generation),
                last_used: self.update,
            },
        );
        Ok(handle)
    }

    /// Binds `id` for a dispatch. A writable binding puts the buffer in the readback set and
    /// marks its GPU bytes unknown; a read-only one leaves both as they were.
    pub(super) fn bind_dispatch(
        &mut self,
        runtime: &mut ProgramRuntime,
        snapshot: &GraphicsSnapshot,
        id: ComputeBufferId,
        writable: bool,
    ) -> Result<BufferHandle, &'static str> {
        let handle = self.upload(runtime, snapshot, id, writable)?;
        if writable {
            self.dispatched.insert(id);
        }
        Ok(handle)
    }

    /// The buffers some dispatch of this update bound writable.
    pub(super) fn bound(&self) -> impl Iterator<Item = (ComputeBufferId, BufferHandle)> + '_ {
        self.dispatched.iter().map(|id| (*id, self.held[id].handle))
    }

    pub(super) fn confirm_unchanged(
        &mut self,
        id: ComputeBufferId,
        generation: u64,
    ) -> Result<(), worldrunner_render_program::error::ProgramError> {
        let held = self.held.get_mut(&id).ok_or(
            worldrunner_render_program::error::ProgramError::InvalidAllocation(
                "compute buffer missing after readback",
            ),
        )?;
        held.generation = Some(generation);
        Ok(())
    }

    pub(super) fn release_constants(&mut self, runtime: &mut ProgramRuntime) {
        self.constants
            .retain(|&handle| runtime.release_buffer(handle).is_err());
    }

    #[cfg(test)]
    pub(super) fn handle(&self, id: ComputeBufferId) -> Option<BufferHandle> {
        Some(self.held.get(&id)?.handle)
    }
}

#[cfg(test)]
mod tests {
    use super::GpuBuffers;
    use worldrunner_world_simulation::graphics::ComputeBufferId;

    #[test]
    fn confirming_an_unheld_buffer_returns_an_error() {
        let mut buffers = GpuBuffers::default();
        assert!(
            buffers
                .confirm_unchanged(ComputeBufferId::from_bits(1), 0)
                .is_err()
        );
    }
}
