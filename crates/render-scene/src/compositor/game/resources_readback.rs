use super::{GameBuffer, GameResourceError, GameResources};
use wgpu::{Buffer, Device};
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
        submit_copy(self, &source, &staging, size, &label)?;
        resolve_staging(&self.device, &staging, &label)
    }
}

fn submit_copy(
    resources: &GameResources,
    source: &Buffer,
    staging: &Buffer,
    size: u64,
    label: &str,
) -> Result<(), GameResourceError> {
    let mut encoder = resources
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(source, 0, staging, 0, size);
    let submitted = resources
        .authority
        .submit_commands([encoder.finish()])
        .map_err(|error| readback_error(label, error))?;
    submitted
        .index()
        .map_err(|error| readback_error(label, error))?;
    Ok(())
}

fn resolve_staging(
    device: &Device,
    staging: &Buffer,
    label: &str,
) -> Result<Vec<u8>, GameResourceError> {
    let (send, receive) = std::sync::mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| readback_error(label, error))?;
    receive
        .recv()
        .map_err(|error| readback_error(label, error))?
        .map_err(|error| readback_error(label, error))?;
    let bytes = staging
        .slice(..)
        .get_mapped_range()
        .map_err(|error| readback_error(label, error))?
        .to_vec();
    staging.unmap();
    Ok(bytes)
}

fn readback_error(label: &str, error: impl std::fmt::Display) -> GameResourceError {
    GameResourceError::Readback {
        label: label.to_owned(),
        reason: error.to_string(),
    }
}
