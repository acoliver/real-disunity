use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::ReadbackError;

#[cfg(feature = "test-support")]
pub(super) mod paired_map;

/// Maps caller-visible staging once the submission that writes it is on the queue (not merely
/// pushed to the submission lane). The host drives device polling.
/// Dropping an unfinished readback unmaps it without waiting for GPU completion.
pub struct AsyncReadback {
    buffer: wgpu::Buffer,
    _owned: Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    /// Behind a lock only so that a readback can be shared; only `&mut` reads take from it.
    pending: Option<std::sync::Mutex<Receiver<Result<(), wgpu::BufferAsyncError>>>>,
    #[cfg(feature = "test-support")]
    read_owner: Option<paired_map::ReadOwner>,
}
impl AsyncReadback {
    pub fn begin(
        buffer: &wgpu::Buffer,
        owned: Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    ) -> Result<Self, ReadbackError> {
        if !buffer.usage().contains(wgpu::BufferUsages::MAP_READ)
            || !buffer.size().is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
        {
            return Err(ReadbackError::Limit);
        }
        let (send, receive) = mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        Ok(Self {
            buffer: buffer.clone(),
            _owned: owned,
            pending: Some(std::sync::Mutex::new(receive)),
            #[cfg(feature = "test-support")]
            read_owner: paired_map::begun(buffer),
        })
    }
    /// Returns immediately. None means the host has not received completion yet.
    pub fn try_read(&mut self) -> Result<Option<Vec<u8>>, ReadbackError> {
        let Some(receiver) = &mut self.pending else {
            return Ok(None);
        };
        let outcome = receiver
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv();
        match outcome {
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                #[cfg(feature = "test-support")]
                paired_map::read(&self.buffer, self.read_owner.as_ref(), None);
                self.pending = None;
                self.buffer.unmap();
                Err(ReadbackError::Callback)
            }
            Ok(result) => {
                self.pending = None;
                let bytes = result.map_err(ReadbackError::Map).and_then(|()| {
                    let mapped = self.buffer.slice(..).get_mapped_range()?;
                    Ok(mapped.to_vec())
                });
                #[cfg(feature = "test-support")]
                paired_map::read(
                    &self.buffer,
                    self.read_owner.as_ref(),
                    bytes.as_deref().ok(),
                );
                self.buffer.unmap();
                bytes.map(Some)
            }
        }
    }
}
impl Drop for AsyncReadback {
    fn drop(&mut self) {
        if self.pending.is_some() {
            #[cfg(feature = "test-support")]
            paired_map::read(&self.buffer, self.read_owner.as_ref(), None);
            self.buffer.unmap();
        }
    }
}
