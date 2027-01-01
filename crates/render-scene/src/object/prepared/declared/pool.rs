//! Uniform buffers of instance groups. An idle one is reused by a later group whose block has the
//! same size.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::{Mutex, RwLock};
use worldrunner_render_gpu::census::{MemoryCensus, MemoryRefusal, ResourceClass, Tracked};

use super::PreparedObjects;
use super::groups::PreparedGroupRecords;

/// The idle buffers, by size.
#[derive(Default)]
pub(super) struct BlockPool {
    idle: Mutex<BTreeMap<u64, Vec<Tracked<wgpu::Buffer>>>>,
}

/// The uniform buffer of one group. The group lists and the frames that draw them share it, and
/// it returns to the pool when the last of them is gone.
pub(crate) struct GroupBlock {
    buffer: Tracked<wgpu::Buffer>,
    /// The whole block, until a submitted frame has uploaded it.
    owed: RwLock<Option<Arc<[u8]>>>,
    /// The last transaction that staged the owed block. A split frame commits twice in one.
    staged_in: AtomicU64,
    pool: Weak<BlockPool>,
}

impl BlockPool {
    /// A block with `contents`, whose length is a multiple of four: an idle buffer that still
    /// owes them, or a new one that holds them.
    pub(super) fn block(
        self: &Arc<Self>,
        contents: Vec<u8>,
        device: &wgpu::Device,
        census: &MemoryCensus,
    ) -> Result<Arc<GroupBlock>, MemoryRefusal> {
        let size = contents.len() as u64;
        let idle = self.idle.lock().get_mut(&size).and_then(Vec::pop);
        let (buffer, owed) = if let Some(buffer) = idle {
            (buffer, Some(contents.into()))
        } else {
            let label = "declared instance group block";
            let buffer = census.create_buffer_init(
                device,
                label,
                ResourceClass::Uniform,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: &contents,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                },
            )?;
            (buffer, None)
        };
        Ok(Arc::new(GroupBlock {
            buffer,
            owed: RwLock::new(owed),
            staged_in: AtomicU64::new(0),
            pool: Arc::downgrade(self),
        }))
    }
}

impl GroupBlock {
    pub(crate) fn buffer(&self) -> &Tracked<wgpu::Buffer> {
        &self.buffer
    }
}

impl Drop for GroupBlock {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            let mut idle = pool.idle.lock();
            idle.entry(self.buffer.size())
                .or_default()
                .push(self.buffer.clone());
        }
    }
}

impl PreparedObjects {
    /// Uploads the blocks of reused buffers that no submitted frame has uploaded yet. A cancelled
    /// frame leaves them owed.
    pub(super) fn stage_group_blocks(
        &self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) {
        let active = self.registered_groups();
        let mut staged = Vec::new();
        for prepared in &active.groups {
            let PreparedGroupRecords::Block(block) = &prepared.records else {
                continue;
            };
            let owed = block.owed.read().clone();
            if let Some(contents) = owed
                && block.staged_in.swap(context.frame_id(), Ordering::Relaxed) != context.frame_id()
            {
                context.upload_buffer(&block.buffer, 0, &contents);
                staged.push(Arc::clone(block));
            }
        }
        if staged.is_empty() {
            return;
        }
        crate::compositor::publication::stage(context, &self.declared.block_pool, move || {
            for block in staged {
                *block.owed.write() = None;
            }
        });
    }
}
