use std::{sync::mpsc, time::Duration};

use crate::{FrameConfig, PostError, targets::extent};

#[path = "readback/paired_terminal.rs"]
mod paired_terminal;
#[cfg(feature = "test-support")]
pub use paired_terminal::{Layout, TerminalObservationResult, TerminalStagingClaim};

#[derive(Debug, thiserror::Error)]
pub enum ReadbackError {
    #[error(transparent)]
    Write(#[from] worldrunner_render_gpu::submission::capture::WriteError),
    #[error(transparent)]
    Transaction(#[from] worldrunner_render_gpu::submission::TransactionError),
    #[error(transparent)]
    Submission(#[from] worldrunner_render_gpu::submission::SubmitError),
    #[error("readback slot already contains an unread capture")]
    Busy,
    #[error(transparent)]
    Config(#[from] PostError),
    #[error("unsupported readback format {0:?}")]
    Format(wgpu::TextureFormat),
    #[error("readback allocation exceeds its byte limit")]
    Limit,
    #[error("short readback: expected {expected} bytes, got {actual}")]
    Short { expected: usize, actual: usize },
    #[error("could not allocate readback image: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
    #[error("GPU readback wait failed: {0}")]
    Poll(#[from] wgpu::PollError),
    #[error("GPU readback mapping failed: {0}")]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("GPU readback completion was not delivered")]
    Callback,
    #[error("GPU readback mapped range unavailable: {0}")]
    Range(#[from] wgpu::MapRangeError),
}

struct LaneCapture<'a> {
    source: &'a wgpu::Texture,
    lanes: u32,
    columns: u32,
    stride: [u32; 2],
    layer: u32,
    width: u32,
    #[cfg(feature = "test-support")]
    transaction: &'a worldrunner_render_gpu::submission::Publications,
}

/// Retained padded staging storage. Returns native texture bytes, with no color conversion.
/// A mutable read prevents overlapping maps. Hosts retain submission/window ownership.
#[derive(Debug)]
pub struct Readback {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    pitch: u32,
    row: usize,
    pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    encoded_transaction: Option<worldrunner_render_gpu::submission::Publications>,
    #[cfg(feature = "test-support")]
    terminal_owner: std::sync::Mutex<Option<std::sync::Arc<()>>>,
}

impl Readback {
    pub fn new(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        config: FrameConfig,
        max_bytes: u64,
    ) -> Result<Self, ReadbackError> {
        FrameConfig {
            format: wgpu::TextureFormat::Rgba8Unorm,
            ..config
        }
        .validate(&device.limits())?;
        if config.samples != 1 {
            return Err(PostError::ReadbackSource.into());
        }
        let bytes = match config.format {
            wgpu::TextureFormat::R16Uint => 2,
            wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Rgba8UnormSrgb
            | wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Bgra8UnormSrgb
            | wgpu::TextureFormat::Rgb10a2Unorm
            | wgpu::TextureFormat::R32Float
            | wgpu::TextureFormat::Rg16Float => 4,
            wgpu::TextureFormat::Rgba16Float | wgpu::TextureFormat::Rg32Float => 8,
            wgpu::TextureFormat::Rgba32Float => 16,
            _ => return Err(ReadbackError::Format(config.format)),
        };
        let row = u64::from(config.size[0]) * bytes;
        let pitch = row.next_multiple_of(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
        let length = pitch
            .checked_mul(u64::from(config.size[1]))
            .ok_or(ReadbackError::Limit)?;
        let buffer = staging_buffer(device, census, length, max_bytes)?;
        Ok(Self {
            buffer,
            size: config.size,
            format: config.format,
            pitch: u32::try_from(pitch).map_err(|_| ReadbackError::Limit)?,
            row: usize::try_from(row).map_err(|_| ReadbackError::Limit)?,
            pending: std::sync::Arc::default(),
            encoded_transaction: None,
            #[cfg(feature = "test-support")]
            terminal_owner: std::sync::Mutex::new(None),
        })
    }

    /// Copies and waits with a bounded deadline. The source must be this device's matching
    /// single-sample `COPY_SRC` texture. Prior rendering must already have been submitted.
    pub fn read(
        &mut self,
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        source: &wgpu::Texture,
    ) -> Result<Vec<u8>, ReadbackError> {
        let prepared = authority
            .prepare(device, |encoder, _| self.encode(encoder, source))
            .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
        let submitted = prepared.submit()?;
        let serial = submitted.serial();
        let bytes = self.read_encoded(device, Some(submitted.index()?))?;
        // The map can complete before another thread's poll records the submission, which
        // would leave the authority busy for the caller's next frame.
        authority.await_completion_record(
            device,
            serial,
            std::time::Instant::now() + Duration::from_secs(30),
        )?;
        Ok(bytes)
    }

    /// Encodes at the caller's capture point. Submit this encoder before `read_encoded`.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
    ) -> Result<(), ReadbackError> {
        if source.width() != self.size[0] || source.height() != self.size[1] {
            return paired_terminal::reject_refusal(PostError::ReadbackSource.into());
        }
        self.encode_lanes(encoder, source, 1, 1, self.size)
    }

    /// Copies logical sample rectangles directly into horizontal lanes in the
    /// retained staging buffer, excluding source padding without a transfer texture.
    pub fn encode_lanes(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        lanes: u32,
        columns: u32,
        stride: [u32; 2],
    ) -> Result<(), ReadbackError> {
        self.encode_lanes_layer(encoder, source, lanes, columns, stride, 0)
    }

    pub fn encode_lanes_layer(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        lanes: u32,
        columns: u32,
        stride: [u32; 2],
        layer: u32,
    ) -> Result<(), ReadbackError> {
        if layer >= source.depth_or_array_layers() {
            return paired_terminal::reject_refusal(PostError::ReadbackSource.into());
        }
        let width = match self.validate_lanes(source, lanes, columns, stride, layer) {
            Ok(width) => width,
            Err(error) => return paired_terminal::reject_refusal(error),
        };
        let mut current =
            match worldrunner_render_gpu::submission::Publications::for_encoder(encoder) {
                Ok(current) => current,
                Err(error) => return paired_terminal::reject_refusal(error.into()),
            };
        let retired = self
            .encoded_transaction
            .as_ref()
            .is_some_and(worldrunner_render_gpu::submission::Publications::capture_retired);
        if (self.pending.load(std::sync::atomic::Ordering::Acquire) && !retired)
            || self
                .encoded_transaction
                .as_ref()
                .is_some_and(|previous| previous.same_transaction(&current))
        {
            paired_terminal::rejected_busy();
            return Err(ReadbackError::Busy);
        }
        let capture = LaneCapture {
            source,
            lanes,
            columns,
            stride,
            layer,
            width,
            #[cfg(feature = "test-support")]
            transaction: &current,
        };
        self.emit_lane_copies(encoder, &capture)?;
        let pending = self.pending.clone();
        if let Err(error) = current.stage_write(self.write_key(), move || {
            pending.store(true, std::sync::atomic::Ordering::Release);
        }) {
            paired_terminal::stage_failed();
            return Err(error.into());
        }
        paired_terminal::stage(&current);
        if retired {
            // Retire the old unread copy before replacing its transaction provenance.
            self.pending
                .store(false, std::sync::atomic::Ordering::Release);
        }
        let transaction = self.encoded_transaction.insert(current);
        paired_terminal::commit(transaction);
        Ok(())
    }

    fn emit_lane_copies(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        capture: &LaneCapture<'_>,
    ) -> Result<(), ReadbackError> {
        let observed_source = wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: capture.layer,
            },
            ..capture.source.as_image_copy()
        };
        let observed_layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(self.pitch),
            rows_per_image: Some(self.size[1]),
        };
        let observed_extent = extent([capture.width, self.size[1]]);
        let row = u64::try_from(self.row).map_err(|_| ReadbackError::Limit)?;
        for lane in 0..capture.lanes {
            let source_copy = wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: lane % capture.columns * capture.stride[0],
                    y: lane / capture.columns * capture.stride[1],
                    z: capture.layer,
                },
                ..observed_source
            };
            let buffer_copy = wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: u64::from(lane) * row / u64::from(capture.lanes),
                    ..observed_layout
                },
            };
            #[cfg(feature = "test-support")]
            let command = paired_terminal::Command {
                source: capture.source,
                staging: &self.buffer,
                lanes: capture.lanes,
                columns: capture.columns,
                stride: capture.stride,
                source_copy,
                destination_copy: buffer_copy,
                extent: observed_extent,
                expected_extent: self.size,
                transaction: capture.transaction,
            };
            #[cfg(feature = "test-support")]
            let Ok(invocation) = paired_terminal::admit(&command) else {
                return Err(PostError::ReadbackSource.into());
            };
            #[cfg(feature = "test-support")]
            let emission = paired_terminal::begin_emission(capture.transaction, encoder);
            encoder.copy_texture_to_buffer(source_copy, buffer_copy, observed_extent);
            #[cfg(feature = "test-support")]
            let emission_token =
                paired_terminal::commit_emission(emission, capture.transaction, encoder);
            #[cfg(feature = "test-support")]
            paired_terminal::complete_emission(invocation, emission_token);
        }
        Ok(())
    }

    fn validate_lanes(
        &self,
        source: &wgpu::Texture,
        lanes: u32,
        columns: u32,
        stride: [u32; 2],
        layer: u32,
    ) -> Result<u32, ReadbackError> {
        if lanes == 0
            || columns == 0
            || !lanes.is_multiple_of(columns)
            || !self.size[0].is_multiple_of(lanes)
        {
            return Err(PostError::ReadbackSource.into());
        }
        let width = self.size[0] / lanes;
        let right = u64::from(columns - 1) * u64::from(stride[0]) + u64::from(width);
        let bottom =
            u64::from(lanes / columns - 1) * u64::from(stride[1]) + u64::from(self.size[1]);
        if right > u64::from(source.width())
            || bottom > u64::from(source.height())
            || source.format() != self.format
            || source.dimension() != wgpu::TextureDimension::D2
            || layer >= source.depth_or_array_layers()
            || source.sample_count() != 1
            || !source.usage().contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(PostError::ReadbackSource.into());
        }
        Ok(width)
    }

    /// Reads a previously encoded and submitted copy, using a single bounded deadline.
    /// `None` waits for all submitted work. No transfer, swizzle or float decoding is applied.
    pub fn read_encoded(
        &mut self,
        device: &wgpu::Device,
        submission: Option<wgpu::SubmissionIndex>,
    ) -> Result<Vec<u8>, ReadbackError> {
        let bytes = read_buffer(device, &self.buffer, submission);
        self.pending
            .store(false, std::sync::atomic::Ordering::Release);
        unpad_rows(self.pitch, self.row, self.size[1], &bytes?)
    }

    /// Starts a nonblocking map of this slot's submitted copy.
    pub fn begin_async(&self) -> Result<crate::contracts::AsyncReadback, ReadbackError> {
        if !self.pending.load(std::sync::atomic::Ordering::Acquire) {
            return Err(ReadbackError::Callback);
        }
        crate::contracts::AsyncReadback::begin(&self.buffer, Some(self.buffer.clone()))
    }

    /// Consumes a completed asynchronous map and releases the retained slot.
    pub fn try_read_async(
        &mut self,
        mapping: &mut crate::contracts::AsyncReadback,
    ) -> Result<Option<Vec<u8>>, ReadbackError> {
        let Some(bytes) = mapping.try_read()? else {
            return Ok(None);
        };
        self.pending
            .store(false, std::sync::atomic::Ordering::Release);
        Ok(Some(unpad_rows(
            self.pitch,
            self.row,
            self.size[1],
            &bytes,
        )?))
    }

    /// Include this retained slot's pending-state key in its capture segment write set.
    pub fn write_key(&self) -> worldrunner_render_gpu::submission::capture::WriteKey {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.buffer.hash(&mut hash);
        worldrunner_render_gpu::submission::capture::WriteKey::Readback(hash.finish())
    }
    pub const fn padded_bytes_per_row(&self) -> u32 {
        self.pitch
    }

    /// Freezes this eligible slot's exact staging handle for a later guarded arm.
    #[cfg(feature = "test-support")]
    pub fn claim_terminal_staging(&self) -> paired_terminal::TerminalStagingClaim {
        paired_terminal::claim_staging(&self.buffer)
    }

    /// Arms one bounded descriptor observation for test-support callers.
    #[cfg(feature = "test-support")]
    pub fn arm_terminal_observation(
        &self,
        claim: &paired_terminal::TerminalStagingClaim,
        source: &wgpu::Texture,
        expected_extent: [u32; 2],
        request_cap: u64,
        device_limit: u64,
        transaction: &worldrunner_render_gpu::submission::Publications,
    ) -> Result<paired_terminal::Observation, paired_terminal::Fault> {
        if !paired_terminal::matches_claim(claim, &self.buffer) {
            return paired_terminal::reject_binding();
        }
        let observation = paired_terminal::arm(
            source,
            &self.buffer,
            expected_extent,
            request_cap,
            device_limit,
            transaction,
        )?;
        *self
            .terminal_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(observation.owner_token());
        Ok(observation)
    }

    /// Takes this owner's result from the one armed test-support observation.
    #[cfg(feature = "test-support")]
    pub fn finish_terminal_observation(
        &self,
        observation: paired_terminal::Observation,
    ) -> Result<paired_terminal::TerminalObservationResult, paired_terminal::Fault> {
        let owner = self
            .terminal_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(owner) = owner.as_ref() else {
            return Err(paired_terminal::Fault::Foreign);
        };
        paired_terminal::finish(owner, &self.buffer, observation)
    }
}

/// Opaque byte readback for caller-authored diagnostic buffers; no inferred ABI.
#[derive(Debug)]
pub struct BufferReadback {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
}

impl BufferReadback {
    pub fn new(device: &wgpu::Device, size: u64, max_bytes: u64) -> Result<Self, ReadbackError> {
        Self::with_census(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            size,
            max_bytes,
        )
    }

    /// Builds a readback whose staging counts under `census`.
    pub fn with_census(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        size: u64,
        max_bytes: u64,
    ) -> Result<Self, ReadbackError> {
        Ok(Self {
            buffer: staging_buffer(device, census, size, max_bytes)?,
        })
    }

    /// Copies the exact configured byte count from offset zero at the caller's capture point.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Buffer,
    ) -> Result<(), ReadbackError> {
        if source.size() < self.buffer.size()
            || !source.usage().contains(wgpu::BufferUsages::COPY_SRC)
        {
            return Err(PostError::ReadbackSource.into());
        }
        encoder.copy_buffer_to_buffer(source, 0, &self.buffer, 0, self.buffer.size());
        Ok(())
    }

    pub fn read_encoded(
        &mut self,
        device: &wgpu::Device,
        submission: Option<wgpu::SubmissionIndex>,
    ) -> Result<Vec<u8>, ReadbackError> {
        read_buffer(device, &self.buffer, submission)
    }
}

fn staging_buffer(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    size: u64,
    max_bytes: u64,
) -> Result<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>, ReadbackError> {
    if size == 0
        || !size.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
        || size > max_bytes.min(device.limits().max_buffer_size)
    {
        return Err(ReadbackError::Limit);
    }
    census
        .create_buffer(
            device,
            "post diagnostic readback",
            worldrunner_render_gpu::census::ResourceClass::Staging,
            &wgpu::BufferDescriptor {
                label: Some("post diagnostic readback"),
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
        .map_err(|refusal| ReadbackError::Config(PostError::Memory(refusal)))
}

fn read_buffer(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    submission: Option<wgpu::SubmissionIndex>,
) -> Result<Vec<u8>, ReadbackError> {
    let result = (|| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let (send, receive) = mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        wait_for_map(
            deadline,
            |timeout| {
                device.poll(wgpu::PollType::Wait {
                    submission_index: submission,
                    timeout: Some(timeout),
                })
            },
            |timeout| receive.recv_timeout(timeout),
        )?;
        let mapped = buffer.slice(..).get_mapped_range()?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(mapped.len())
            .map_err(ReadbackError::Allocation)?;
        bytes.extend_from_slice(&mapped);
        Ok(bytes)
    })();
    buffer.unmap();
    result
}

/// Shares a single deadline between GPU polling and callback delivery, including concurrent pollers.
pub fn wait_for_map(
    deadline: std::time::Instant,
    poll: impl FnOnce(Duration) -> Result<wgpu::PollStatus, wgpu::PollError>,
    receive: impl FnOnce(Duration) -> Result<Result<(), wgpu::BufferAsyncError>, mpsc::RecvTimeoutError>,
) -> Result<(), ReadbackError> {
    poll(deadline.saturating_duration_since(std::time::Instant::now()))?;
    receive(deadline.saturating_duration_since(std::time::Instant::now())).map_err(|error| {
        match error {
            mpsc::RecvTimeoutError::Timeout => ReadbackError::Poll(wgpu::PollError::Timeout),
            mpsc::RecvTimeoutError::Disconnected => ReadbackError::Callback,
        }
    })??;
    Ok(())
}

/// Checks the complete padded extent, then strips rows without changing texture bytes.
pub fn unpad_rows(
    pitch: u32,
    row: usize,
    height: u32,
    bytes: &[u8],
) -> Result<Vec<u8>, ReadbackError> {
    let pitch = usize::try_from(pitch).map_err(|_| ReadbackError::Limit)?;
    let height = usize::try_from(height).map_err(|_| ReadbackError::Limit)?;
    let expected = pitch.checked_mul(height).ok_or(ReadbackError::Limit)?;
    if pitch == 0 || row > pitch {
        return Err(ReadbackError::Limit);
    }
    if bytes.len() < expected {
        return Err(ReadbackError::Short {
            expected,
            actual: bytes.len(),
        });
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(row.checked_mul(height).ok_or(ReadbackError::Limit)?)
        .map_err(ReadbackError::Allocation)?;
    for bytes in bytes[..expected].chunks_exact(pitch) {
        result.extend_from_slice(&bytes[..row]);
    }
    Ok(result)
}
