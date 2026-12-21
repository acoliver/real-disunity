use super::{GameBuffer, GameResourceError, GameResources};
use worldrunner_render_gpu::census::ResourceClass;

impl GameResources {
    /// Reads a declared buffer after submitting a staging copy. Intended for engine tests.
    #[cfg(feature = "test-support")]
    pub fn read_buffer(&self, handle: GameBuffer) -> Result<Vec<u8>, GameResourceError> {
        let (label, source, size) = {
            let store = self.store.read();
            let declared = self.buffer(&store, handle)?;
            (
                declared.label.clone(),
                declared.buffer.clone(),
                declared.buffer.size(),
            )
        };
        let staging = self
            .authority
            .census()
            .create_buffer(
                &self.device,
                &format!("{label} readback"),
                ResourceClass::Staging,
                &wgpu::BufferDescriptor {
                    label: Some(&format!("{label} readback")),
                    size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                },
            )
            .map_err(GameResourceError::from)?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(&source, 0, &staging, 0, size);
        let submitted = self
            .authority
            .submit_commands([encoder.finish()])
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?;
        submitted
            .index()
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?;
        let (send, receive) = std::sync::mpsc::channel();
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?;
        receive
            .recv()
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?;
        let bytes = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|error| GameResourceError::Readback {
                label: label.clone(),
                reason: error.to_string(),
            })?
            .to_vec();
        staging.unmap();
        Ok(bytes)
    }
}
