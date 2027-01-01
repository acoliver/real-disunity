use glam::Mat4;
use wgpu::Buffer;
use worldrunner_render_program::runtime::PassCommands;

use super::super::DrawCount;
use super::super::lod_material::Draw;
use super::super::mesh_arena::GpuMesh;
use super::super::visibility::{Bounds, Frustum};
use super::{Instances, Named, Recorder};
use crate::object::Winding;
use crate::object::prepared::PreparedObjects;
use crate::object::prepared::declared::{DeclaredSelector, groups::PreparedGroupRecords};

/// Builds the pipelines of every choice a frame source can select in `context`.
pub(in crate::draw) fn prepare_every_choice(
    objects: &PreparedObjects,
    context: &crate::object::program::Context,
    pipeline_indices: &[usize],
) -> Result<(), worldrunner_render_post::FrameError> {
    objects
        .prepare_every_choice(context, pipeline_indices)
        .map_err(|refusal| group_preparation_error(refusal.to_string()))
}

pub(in crate::draw) fn prepare_registered_group_pipelines(
    objects: &PreparedObjects,
    context: &crate::object::program::Context,
    pipeline_indices: &[usize],
) -> Result<(), worldrunner_render_post::FrameError> {
    let active = objects.registered_groups();
    for prepared in &active.groups {
        let group = &prepared.group;
        let Some(&pipeline) = pipeline_indices.get(group.draw.material) else {
            return Err(group_preparation_error(format!(
                "instance group {} references missing pipeline material {}",
                group.id, group.draw.material
            )));
        };
        objects
            .declared_choice_pipeline(
                context,
                group_pipeline(pipeline, group.draw.winding),
                group.draw.material,
                group.format,
                DeclaredSelector::of(group),
            )
            .map_err(|error| group_preparation_error(error.to_string()))?;
        objects
            .group_set(context, pipeline, prepared)
            .map_err(|error| group_preparation_error(error.to_string()))?;
    }
    Ok(())
}

/// The pipeline index of a group's draws, shared by preparation and recording. A two-sided group
/// keeps the ordinary front face, so its shader still sees which face it draws.
fn group_pipeline(material_pipeline: usize, winding: Winding) -> usize {
    crate::pipeline::with_winding(material_pipeline, winding == Winding::Mirrored)
}

fn group_preparation_error(reason: String) -> worldrunner_render_post::FrameError {
    worldrunner_render_post::FrameError::FeaturePreparation {
        feature: "declared instance groups",
        reason,
    }
}

/// Records the active groups and counts those whose draw was recorded.
pub(super) fn record_registered_groups<P: PassCommands + ?Sized>(
    recorder: &mut Recorder<'_, P>,
    meshes: &[GpuMesh],
    view_projection: Mat4,
    pipeline_indices: &[usize],
) -> DrawCount {
    let mut drawn = DrawCount::default();
    let frustum = Frustum::new(view_projection);
    let active = recorder.objects.registered_groups();
    for prepared in &active.groups {
        let selected = group_draw(
            recorder.objects,
            meshes,
            pipeline_indices,
            prepared,
            &frustum,
            active.sourced,
        );
        let Some((draw, vertices, indices, records)) = selected else {
            continue;
        };
        let instances = Instances {
            current: records,
            previous: None,
            skin: None,
        };
        recorder.group = Some(std::sync::Arc::clone(prepared));
        recorder.pass.named = Named::ALL;
        recorder.record(draw, &vertices, &indices, &instances);
        if recorder.failure.is_some() {
            break;
        }
        drawn.draw(u64::from(prepared.group.count));
    }
    recorder.group = None;
    drawn
}

fn group_draw(
    objects: &PreparedObjects,
    meshes: &[GpuMesh],
    pipeline_indices: &[usize],
    prepared: &crate::object::prepared::declared::groups::PreparedGroup,
    frustum: &Frustum,
    sourced: bool,
) -> Option<(Draw, Buffer, Buffer, Option<Buffer>)> {
    let group = &prepared.group;
    if group.count == 0
        || (!sourced
            && !frustum.intersects(Bounds {
                min: group.bounds[0],
                max: group.bounds[1],
            }))
    {
        return None;
    }
    let records = match &prepared.records {
        PreparedGroupRecords::Empty => return None,
        PreparedGroupRecords::Block(_) => None,
        PreparedGroupRecords::Resident(records) => Some(records.resource()),
    };
    let level = &meshes[group.draw.mesh].lods[group.draw.level];
    let first = level.indices.first();
    Some((
        Draw {
            pipeline: group_pipeline(pipeline_indices[group.draw.material], group.draw.winding),
            material: group.draw.material,
            geometry: level.layout,
            declared: Some(crate::draw::mesh_arena::DeclaredDraw {
                format: group.format,
                selector: DeclaredSelector::of(group),
                unpack_offset: objects
                    .declared_unpack_slot(group.draw.mesh, group.draw.level)?
                    .0,
            }),
            level: group.draw.level,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_winding_is_shared_for_preparation_and_recording() {
        assert_eq!(
            group_pipeline(7, Winding::Ordinary),
            crate::pipeline::with_winding(7, false)
        );
        assert_eq!(
            group_pipeline(7, Winding::Mirrored),
            crate::pipeline::with_winding(7, true)
        );
        assert_eq!(
            group_pipeline(7, Winding::TwoSided),
            crate::pipeline::with_winding(7, false)
        );
    }
}
