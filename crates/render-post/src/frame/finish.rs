//! Recording what a context staged, in staging order, once every preparation succeeded.
//!
//! Compute work staged one after another, dispatches and prepared commands with a compute form,
//! is recorded into one compute pass, which the next copy or prepared commands without a compute
//! form end. wgpu-core encodes every compute pass into two command buffers that it holds until the
//! frame submits, and Metal's queue refuses the one after 4096, so a pass for each dispatch limits
//! how much a frame can prepare. Inside one pass wgpu-core gives each dispatch its own usage scope
//! and the barriers it needs after the dispatches before it, so a dispatch still reads what the
//! one before it wrote.
use super::prepare::BufferRegion;
use super::{FrameError, PrepareContext, PreparedCompute, Staged, prepared};

/// The label of the compute pass a run of staged compute work shares. Each staged item in it is
/// named by a debug group of its own label.
const COMPUTE_RUN: &str = "prepared compute";

impl PrepareContext<'_> {
    /// Publishes staged copies and dispatches after preparations and prepared commands succeed.
    ///
    /// # Panics
    /// When the owner of staged prepared commands refuses to record them. Only the features'
    /// preparation of a frame stages prepared commands, and the frame finishes it reporting the
    /// refusal instead.
    pub fn finish(self) -> Vec<wgpu::Buffer> {
        self.finish_preparation()
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// Records work staged since the previous point and returns buffers retained by both points.
    /// Prepared commands are recorded after preparation and before commits; commit work is
    /// recorded here. Compute work staged one after another shares one compute pass within each
    /// recording point.
    ///
    /// # Errors
    /// [`FrameError::PreparedRefused`] when the owner of staged prepared commands refuses to
    /// record them; what was staged before them is recorded and the frame must be cancelled.
    pub(crate) fn finish_preparation(mut self) -> Result<Vec<wgpu::Buffer>, FrameError> {
        self.record_staged()?;
        Ok(self.retained)
    }

    /// Records work staged since the previous point, retaining buffers until the frame submits.
    /// Prepared commands may refuse only at the pre-commit recording point.
    pub(crate) fn record_staged(&mut self) -> Result<(), FrameError> {
        let mut retained = Vec::with_capacity(self.staged.len());
        let mut staged = std::mem::take(&mut self.staged).into_iter();
        'runs: loop {
            // Declare the pass first so the current item and unvisited tail drop before it.
            let mut pass;
            let mut rest = staged;
            let Some(item) = rest.next() else {
                break;
            };
            match Work::classify(&item) {
                Work::Compute(compute) => {
                    pass = self
                        .encoder
                        .begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some(COMPUTE_RUN),
                            timestamp_writes: None,
                        });
                    compute.record(&mut pass)?;
                    drop(item);
                    for next in rest.by_ref() {
                        match Work::classify(&next) {
                            Work::Compute(compute) => compute.record(&mut pass)?,
                            work => {
                                drop(pass);
                                record_boundary(self.encoder, &work, &mut retained)?;
                                staged = rest;
                                continue 'runs;
                            }
                        }
                    }
                    // The final run is exhausted; drop the iterator before the pass.
                    break;
                }
                work => record_boundary(self.encoder, &work, &mut retained)?,
            }
            staged = rest;
        }
        self.retained.extend(retained);
        Ok(())
    }
}

/// One staged item classified once, at the point it is reached in staging order.
enum Work<'a> {
    Copy {
        source: &'a BufferRegion,
        destination: &'a BufferRegion,
        bytes: u64,
    },
    TextureCopy {
        source: &'a wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        destination: &'a wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        size: wgpu::Extent3d,
    },
    BufferToTexture {
        source: &'a BufferRegion,
        destination: &'a wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    },
    Compute(Compute<'a>),
    Prepared {
        label: &'static str,
        commands: &'a dyn super::PreparedCommands,
    },
}

impl<'a> Work<'a> {
    fn classify(staged: &'a Staged) -> Self {
        match staged {
            Staged::Copy {
                source,
                destination,
                bytes,
            } => Self::Copy {
                source,
                destination,
                bytes: *bytes,
            },
            Staged::TextureCopy {
                source,
                destination,
                size,
            } => Self::TextureCopy {
                source,
                destination,
                size: *size,
            },
            Staged::BufferToTexture {
                source,
                destination,
                layout,
                size,
            } => Self::BufferToTexture {
                source,
                destination,
                layout: *layout,
                size: *size,
            },
            Staged::Dispatch {
                label,
                pipeline,
                group,
                workgroups,
            } => Self::Compute(Compute::Dispatch {
                label,
                pipeline,
                group,
                workgroups: *workgroups,
            }),
            Staged::Prepared { label, commands } => match commands.compute() {
                Some(compute) => Self::Compute(Compute::Prepared {
                    label,
                    commands: compute,
                }),
                None => Self::Prepared {
                    label,
                    commands: commands.as_ref(),
                },
            },
        }
    }
}

fn record_boundary(
    encoder: &mut wgpu::CommandEncoder,
    work: &Work<'_>,
    retained: &mut Vec<wgpu::Buffer>,
) -> Result<(), FrameError> {
    match *work {
        Work::Copy {
            source,
            destination,
            bytes,
        } => {
            encoder.copy_buffer_to_buffer(
                &source.buffer,
                source.offset,
                &destination.buffer,
                destination.offset,
                bytes,
            );
            retained.push(source.buffer.clone());
        }
        Work::TextureCopy {
            source,
            destination,
            size,
        } => encoder.copy_texture_to_texture(
            super::prepare::borrowed(source),
            super::prepare::borrowed(destination),
            size,
        ),
        Work::BufferToTexture {
            source,
            destination,
            mut layout,
            size,
        } => {
            layout.offset = source.offset;
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &source.buffer,
                    layout,
                },
                super::prepare::borrowed(destination),
                size,
            );
            retained.push(source.buffer.clone());
        }
        Work::Prepared { label, commands } => prepared::record(encoder, label, commands)?,
        Work::Compute(_) => unreachable!("compute work stays in its pass"),
    }
    Ok(())
}

/// Staged work that shares a compute pass with the compute work staged next to it.
enum Compute<'a> {
    Dispatch {
        label: &'static str,
        pipeline: &'a wgpu::ComputePipeline,
        group: &'a wgpu::BindGroup,
        workgroups: [u32; 3],
    },
    Prepared {
        label: &'static str,
        commands: &'a dyn PreparedCompute,
    },
}

impl Compute<'_> {
    /// Records the work into `pass`, named by a debug group of its label.
    fn record(&self, pass: &mut wgpu::ComputePass<'_>) -> Result<(), FrameError> {
        match *self {
            Self::Dispatch {
                label,
                pipeline,
                group,
                workgroups: [x, y, z],
            } => {
                pass.push_debug_group(label);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(x, y, z);
                pass.pop_debug_group();
                Ok(())
            }
            Self::Prepared { label, commands } => {
                prepared::check(label, commands)?;
                commands.record_in_pass(pass, label);
                Ok(())
            }
        }
    }
}
