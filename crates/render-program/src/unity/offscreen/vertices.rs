//! Select vertex streams from immutable mesh and program descriptions, then import them anew.

use std::ops::Range;

use worldrunner_render_post::contracts::{BufferUse, BufferUseKind, BufferView, ResourceLifetime};

use crate::draw::VertexInput;
use crate::ids::MeshId;
use crate::resources::BufferHandle;

use super::defaults::{DefaultBuffers, default_for};
use super::error::OffscreenError;
use super::meshes::MeshInfo;
use super::plan::{ProgramEntry, Services};

type DefaultedChannel = (i8, i8, wgpu::VertexFormat);

#[derive(Default)]
pub(super) struct VertexPlan {
    pub(super) inputs: Vec<VertexInput>,
    pub(super) views: Vec<BufferView>,
    pub(super) uses: Vec<BufferUse>,
    pub(super) defaulted: Vec<DefaultedChannel>,
}

pub(super) struct VertexStream {
    buffer: BufferHandle,
    range: Range<u64>,
    stride: u64,
    attribute: wgpu::VertexAttribute,
    defaulted: Option<DefaultedChannel>,
}

/// Shader input numbers below 13 are locations; other tables start their numbering at 13.
fn input_base(table: &[[i8; 2]]) -> Result<i8, OffscreenError> {
    const PROGRAM_INPUT_BASE: i8 = 13;
    let mut inputs = table.iter().map(|pair| pair[1]);
    let Some(first) = inputs.next() else {
        return Ok(0);
    };
    let (low, high) = inputs.fold((first, first), |(low, high), input| {
        (low.min(input), high.max(input))
    });
    match (low >= PROGRAM_INPUT_BASE, high >= PROGRAM_INPUT_BASE) {
        (true, true) => Ok(PROGRAM_INPUT_BASE),
        (false, false) => Ok(0),
        _ => Err(OffscreenError::MixedInputNumbering { low, high }),
    }
}

pub(super) fn select(
    info: &MeshInfo,
    mesh: MeshId,
    entry: &ProgramEntry,
    defaults: DefaultBuffers,
) -> Result<Vec<VertexStream>, OffscreenError> {
    let channels = &entry.variant.channels.channels;
    let base = input_base(channels)?;
    let mut streams = Vec::new();
    for &[source, target] in channels {
        let location = u32::try_from(target - base).map_err(|_| OffscreenError::BadMesh {
            mesh,
            reason: format!("the shader input {target} is negative"),
        })?;
        if !entry.inputs.contains(location) {
            continue;
        }
        let (buffer, range, stride, format, defaulted) = if let Some(channel) = info.channel(source)
        {
            (
                info.buffer,
                channel.range.clone(),
                channel.format.stride(),
                channel.format.vertex_format(),
                None,
            )
        } else {
            let constant = default_for(source, location, &entry.inputs).ok_or(
                OffscreenError::MissingChannel {
                    mesh,
                    channel: source,
                    input: target,
                },
            )?;
            (
                defaults.buffer(constant.fill),
                0..DefaultBuffers::LEN,
                0,
                constant.format,
                Some((source, target, constant.format)),
            )
        };
        streams.push(VertexStream {
            buffer,
            range,
            stride,
            attribute: wgpu::VertexAttribute {
                format,
                offset: 0,
                shader_location: location,
            },
            defaulted,
        });
    }
    Ok(streams)
}

impl Services<'_> {
    pub(super) fn apply_vertices(
        &mut self,
        mesh: MeshId,
        streams: &[VertexStream],
    ) -> Result<VertexPlan, OffscreenError> {
        let mesh_buffer = self.meshes.get(mesh)?.buffer;
        self.shares
            .push(self.runtime.store.buffer_reservation(mesh_buffer)?);
        let buffer = self.runtime.gpu_buffer(mesh_buffer)?;
        let mesh_key =
            self.tracker
                .import_buffer(&buffer, ResourceLifetime::ImportedReadOnly, Some(0))?;
        let mut plan = VertexPlan::default();
        for stream in streams {
            let key = if let Some(defaulted) = stream.defaulted {
                plan.defaulted.push(defaulted);
                self.shares
                    .push(self.runtime.store.buffer_reservation(stream.buffer)?);
                let buffer = self.runtime.gpu_buffer(stream.buffer)?;
                self.tracker
                    .import_buffer(&buffer, ResourceLifetime::ImportedReadOnly, Some(0))?
            } else {
                mesh_key
            };
            let view = self.tracker.buffer_view(key, stream.range.clone(), 0)?;
            plan.uses
                .push(BufferUse::read(view.clone(), BufferUseKind::Vertex));
            plan.views.push(view);
            plan.inputs.push(VertexInput {
                buffer: stream.buffer,
                stride: stream.stride,
                step: wgpu::VertexStepMode::Vertex,
                attributes: vec![stream.attribute],
            });
        }
        Ok(plan)
    }
}
