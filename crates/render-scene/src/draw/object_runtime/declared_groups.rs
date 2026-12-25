use glam::Mat4;
use wgpu::Buffer;
use worldrunner_render_program::runtime::PassCommands;

use super::super::lod_material::Draw;
use super::super::mesh_arena::GpuMesh;
use super::super::visibility::{Bounds, Frustum};
use super::{Instances, Named, Recorder};
use crate::object::prepared::{PreparedObjects, declared::groups::PreparedGroupRecords};

pub(in crate::draw) fn prepare_registered_group_pipelines(
    objects: &PreparedObjects,
    context: &crate::object::program::Context,
    pipeline_indices: &[usize],
) -> Result<(), worldrunner_render_post::FrameError> {
    for prepared in objects.registered_groups() {
        let group = &prepared.group;
        let Some(&pipeline) = pipeline_indices.get(group.draw.material) else {
            return Err(group_preparation_error(format!(
                "instance group {} references missing pipeline material {}",
                group.id, group.draw.material
            )));
        };
        objects
            .declared_pipeline(
                context,
                group_pipeline(pipeline),
                group.draw.material,
                group.format,
            )
            .map_err(|error| group_preparation_error(error.to_string()))?;
    }
    Ok(())
}

/// The pipeline index of a group's draws, the same when it is prepared and when it is drawn.
/// A group has no mirrored placement.
fn group_pipeline(material_pipeline: usize) -> usize {
    crate::pipeline::with_winding(material_pipeline, false)
}

fn group_preparation_error(reason: String) -> worldrunner_render_post::FrameError {
    worldrunner_render_post::FrameError::FeaturePreparation {
        feature: "declared instance groups",
        reason,
    }
}

pub(super) fn record_registered_groups<P: PassCommands + ?Sized>(
    recorder: &mut Recorder<'_, P>,
    meshes: &[GpuMesh],
    view_projection: Mat4,
    pipeline_indices: &[usize],
) {
    let frustum = Frustum::new(view_projection);
    let count = recorder.objects.registered_groups().len();
    for index in 0..count {
        let selected = group_draw(
            recorder.objects,
            meshes,
            pipeline_indices,
            &recorder.objects.registered_groups()[index],
            &frustum,
        );
        let Some((draw, vertices, indices, records)) = selected else {
            continue;
        };
        let instances = Instances {
            current: records,
            previous: None,
            skin: None,
        };
        recorder.pass.named = Named::ALL;
        recorder.record(draw, &vertices, &indices, &instances);
        if recorder.failure.is_some() {
            break;
        }
    }
}

fn group_draw(
    objects: &PreparedObjects,
    meshes: &[GpuMesh],
    pipeline_indices: &[usize],
    prepared: &crate::object::prepared::declared::groups::PreparedGroup,
    frustum: &Frustum,
) -> Option<(Draw, Buffer, Buffer, Buffer)> {
    let group = &prepared.group;
    if group.count == 0
        || !frustum.intersects(Bounds {
            min: group.bounds[0],
            max: group.bounds[1],
        })
    {
        return None;
    }
    let records = match &prepared.records {
        PreparedGroupRecords::Empty => return None,
        PreparedGroupRecords::Resident(records) => records.resource(),
    };
    let level = &meshes[group.draw.mesh].lods[group.draw.level];
    let first = level.indices.first();
    Some((
        Draw {
            pipeline: group_pipeline(pipeline_indices[group.draw.material]),
            material: group.draw.material,
            geometry: level.layout,
            declared: Some(crate::draw::mesh_arena::DeclaredDraw {
                format: group.format,
                unpack_offset: objects
                    .declared_unpack_slot(group.draw.mesh, group.draw.level)?
                    .0,
            }),
            indices: first + group.draw.indices.start..first + group.draw.indices.end,
            base_vertex: level.vertices.base_vertex(),
            instances: 0..group.count,
            whole: true,
        },
        level.vertices.buffer().clone(),
        level.indices.buffer().clone(),
        records,
    ))
}
