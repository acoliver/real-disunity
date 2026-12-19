//! Select vertex streams from immutable mesh and program descriptions, then import them anew.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_post::contracts::{
    AllocationKey, BufferUse, BufferUseKind, BufferView, DrawGeometry, IndexBinding,
    ResourceLifetime,
};

use crate::draw::VertexInput;
use crate::ids::MeshId;
use crate::resources::BufferHandle;

use super::defaults::{DefaultBuffers, default_for};
use super::error::OffscreenError;
use super::meshes::{IndexInfo, MeshInfo};
use super::plan::{ProgramEntry, Services};
use super::selection::DrawSource;

type DefaultedChannel = (i8, i8, wgpu::VertexFormat);

#[derive(Default)]
pub(super) struct VertexPlan {
    pub(super) inputs: Arc<[VertexInput]>,
    pub(super) views: Vec<BufferView>,
    pub(super) uses: Vec<BufferUse>,
    pub(super) defaulted: Arc<[DefaultedChannel]>,
}

struct VertexStream {
    range: Range<u64>,
    input: VertexInput,
    defaulted: Option<DefaultedChannel>,
}

/// CPU-only recipe. The selection key covers the mesh allocation (including its channel and
/// index layout), sub-mesh slot, program and generated ranges. Default buffers live with the state.
pub(super) struct GeometryDescription {
    pub(super) cache_key: u64,
    mesh: Option<BufferHandle>,
    ranges: Vec<Range<u64>>,
    inputs: Arc<[VertexInput]>,
    defaulted: Arc<[DefaultedChannel]>,
    index: Option<IndexInfo>,
    elements: Range<u32>,
    base_vertex: i32,
    instances: Range<u32>,
}

pub(super) struct PlannedGeometry {
    pub(super) vertices: VertexPlan,
    pub(super) draw: DrawGeometry,
    pub(super) index_use: Option<BufferUse>,
}

impl PlannedGeometry {
    /// The geometry drawn `instances` times, or as many times as the draw args `indirect` name.
    pub(super) fn with_indirect(
        &self,
        instances: Range<u32>,
        indirect: Option<BufferView>,
    ) -> DrawGeometry {
        DrawGeometry {
            instances,
            indirect,
            ..self.draw.clone()
        }
    }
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

fn select(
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
            range,
            input: VertexInput {
                buffer,
                stride,
                step: wgpu::VertexStepMode::Vertex,
                attributes: vec![wgpu::VertexAttribute {
                    format,
                    offset: 0,
                    shader_location: location,
                }],
            },
            defaulted,
        });
    }
    Ok(streams)
}

impl GeometryDescription {
    pub(super) fn describe(
        svc: &Services<'_>,
        source: DrawSource,
        entry: &ProgramEntry,
    ) -> Result<Self, OffscreenError> {
        let mut geometry = Self {
            cache_key: 0,
            mesh: None,
            inputs: Arc::default(),
            ranges: Vec::new(),
            defaulted: Arc::default(),
            index: None,
            elements: 0..0,
            base_vertex: 0,
            instances: 0..1,
        };
        let Some(mesh) = source.mesh() else {
            if let DrawSource::Generated(_, _, vertices, instances) = source {
                geometry.elements = 0..vertices;
                geometry.instances = 0..instances;
            }
            return Ok(geometry.with_cache_key());
        };
        let info = svc.meshes.get(mesh)?;
        let mut inputs = Vec::new();
        let mut defaulted = Vec::new();
        for stream in select(info, mesh, entry, svc.defaults)? {
            geometry.ranges.push(stream.range);
            inputs.push(stream.input);
            defaulted.extend(stream.defaulted);
        }
        geometry.inputs = inputs.into();
        geometry.defaulted = defaulted.into();
        geometry.mesh = Some(info.buffer);
        match source {
            DrawSource::Renderer(_, _, slot, _) => {
                // The caller already checked that the draw has a nonempty sub-mesh.
                let sub = info.sub_meshes[slot];
                geometry.elements = sub.first..sub.first + sub.count;
                geometry.base_vertex = sub.base_vertex;
                geometry.index = info.index.as_ref().map(|index| IndexInfo {
                    format: index.format,
                    range: index.range.clone(),
                });
            }
            DrawSource::Blit(..) => {
                if info.index.is_some() || info.vertex_count % 3 != 0 {
                    return Err(OffscreenError::BadMesh {
                        mesh,
                        reason: "a blit mesh is triangles with no index buffer".to_owned(),
                    });
                }
                geometry.elements = 0..info.vertex_count;
            }
            DrawSource::Generated(..) => unreachable!(),
        }
        Ok(geometry.with_cache_key())
    }

    fn with_cache_key(mut self) -> Self {
        let mut key = DefaultHasher::new();
        self.mesh.hash(&mut key);
        self.ranges.hash(&mut key);
        self.inputs.len().hash(&mut key);
        for input in &*self.inputs {
            (
                input.buffer,
                input.stride,
                input.step,
                input.attributes.len(),
            )
                .hash(&mut key);
            for attr in &input.attributes {
                (attr.format, attr.offset, attr.shader_location).hash(&mut key);
            }
        }
        self.defaulted.hash(&mut key);
        self.index
            .as_ref()
            .map(|index| (&index.range, index.format))
            .hash(&mut key);
        (&self.elements, self.base_vertex, &self.instances).hash(&mut key);
        self.cache_key = key.finish();
        self
    }

    pub(super) fn same_recipe(&self, other: &Self) -> bool {
        self.mesh == other.mesh
            && self.ranges == other.ranges
            && self.inputs.len() == other.inputs.len()
            && self
                .inputs
                .iter()
                .zip(other.inputs.iter())
                .all(|(left, right)| {
                    left.buffer == right.buffer
                        && left.stride == right.stride
                        && left.step == right.step
                        && left.attributes.len() == right.attributes.len()
                        && left.attributes.iter().zip(&right.attributes).all(|(a, b)| {
                            a.format == b.format
                                && a.offset == b.offset
                                && a.shader_location == b.shader_location
                        })
                })
            && self.defaulted == other.defaulted
            && same_index(self.index.as_ref(), other.index.as_ref())
            && self.elements == other.elements
            && self.base_vertex == other.base_vertex
            && self.instances == other.instances
    }

    /// Imports again the buffers a cached registration of this recipe imported, so the list being
    /// kept journals them. Nothing is done when no list is being kept.
    pub(super) fn note_imports(&self, svc: &mut Services<'_>) -> Result<(), OffscreenError> {
        if !svc.journal.is_recording() {
            return Ok(());
        }
        let mut seen: Vec<BufferHandle> = Vec::new();
        let handles = self
            .mesh
            .into_iter()
            .chain(self.inputs.iter().map(|input| input.buffer));
        for handle in handles {
            if !seen.contains(&handle) {
                seen.push(handle);
                import(svc, handle)?;
            }
        }
        Ok(())
    }

    pub(super) fn register(
        &self,
        svc: &mut Services<'_>,
    ) -> Result<PlannedGeometry, OffscreenError> {
        let mut vertices = VertexPlan {
            inputs: self.inputs.clone(),
            defaulted: self.defaulted.clone(),
            ..VertexPlan::default()
        };
        let mut index_binding = None;
        let mut index_use = None;
        if let Some(mesh) = self.mesh {
            let mesh_key = import(svc, mesh)?;
            for (input, range) in self.inputs.iter().zip(&self.ranges) {
                let key = if input.buffer == mesh {
                    mesh_key
                } else {
                    import(svc, input.buffer)?
                };
                let (view, registered) = svc.tracker.shared_buffer_view(key, range.clone(), 0)?;
                record_geometry_view(svc, registered);
                vertices
                    .uses
                    .push(BufferUse::read(view.clone(), BufferUseKind::Vertex));
                vertices.views.push(view);
            }
            if let Some(index) = &self.index {
                let (view, registered) =
                    svc.tracker
                        .shared_buffer_view(mesh_key, index.range.clone(), 0)?;
                record_geometry_view(svc, registered);
                index_binding = Some(IndexBinding {
                    view: view.clone(),
                    format: index.format,
                });
                index_use = Some(BufferUse::read(view, BufferUseKind::Index));
            }
        }
        let geometry = DrawGeometry {
            vertex_buffers: vertices.views.clone(),
            index: index_binding,
            elements: self.elements.clone(),
            base_vertex: self.base_vertex,
            instances: self.instances.clone(),
            indirect: None,
        };
        Ok(PlannedGeometry {
            vertices,
            draw: geometry,
            index_use,
        })
    }
}

/// Imports a mesh or structured buffer for reading, and holds its storage for the frame.
pub(super) fn import(
    svc: &mut Services<'_>,
    handle: BufferHandle,
) -> Result<AllocationKey, OffscreenError> {
    svc.shares
        .push(svc.runtime.store.buffer_reservation(handle)?);
    let buffer = svc.runtime.gpu_buffer(handle)?;
    let key = svc
        .tracker
        .import_buffer(&buffer, ResourceLifetime::ImportedReadOnly, Some(0))?;
    svc.journal.buffer(handle, key);
    Ok(key)
}
fn record_geometry_view(svc: &Services<'_>, registered: bool) {
    #[cfg(feature = "test-support")]
    if registered && let Some(metrics) = svc.metrics {
        metrics
            .geometry_view_requests
            .set(metrics.geometry_view_requests.get() + 1);
    }
    #[cfg(not(feature = "test-support"))]
    let _ = (svc, registered);
}
fn same_index(left: Option<&IndexInfo>, right: Option<&IndexInfo>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.range == right.range && left.format == right.format,
        (None, None) => true,
        _ => false,
    }
}
