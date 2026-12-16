use crate::{Frame, Shape};
use worldrunner::scene::{
    plan::{
        MaterialHandle, MeshHandle, RenderScene, SceneGeometry, SceneObject, SceneParts,
        SceneTransform,
    },
    viewer::{ObjectId, RetainedHost, RetainedUpdate, SceneObjectEdit},
};

mod camera;
mod lighting;
mod materials;
mod primitives;
#[cfg(test)]
#[path = "scene/tests.rs"]
mod tests;

pub(crate) fn create(
    frame: &Frame,
    title: &str,
    width: u32,
    height: u32,
) -> Result<RetainedHost, String> {
    let shapes = &frame.objects;
    let meshes = primitives::build(shapes)?;
    let materials = materials::build(shapes)?;
    let objects = scene_objects(shapes, &meshes.handles, &materials.handles)?;
    let camera = camera::CameraSetup::from_frame(frame.camera)?;
    let effects = lighting::effects(camera.lens)?;
    let scene = RenderScene::new(SceneParts {
        resources: materials.resources,
        geometry: SceneGeometry::new(meshes.meshes, objects).map_err(|error| error.to_string())?,
        terrain: None,
        effects: Some(effects),
    })
    .map_err(|error| error.to_string())?
    .with_local_lights(lighting::local_lights()?)
    .map_err(|error| error.to_string())?;
    RetainedHost::new(scene, camera::viewer_options(title, width, height, camera))
        .map_err(|error| error.to_string())
}

pub(crate) fn update(
    host: &mut RetainedHost,
    previous: &Frame,
    next: &Frame,
) -> Result<(), String> {
    validate_fixed_layout(previous, next)?;
    let camera = camera::CameraSetup::from_frame(next.camera)?;
    let edits = position_edits(host, next)?;
    if previous.camera != next.camera {
        host.apply(RetainedUpdate::Camera {
            pose: camera.pose,
            lens: camera.lens,
            convention: worldrunner::scene::camera::ViewConvention::RIGHT_HANDED,
        })
        .map_err(|error| error.to_string())?;
    }
    if !edits.is_empty() {
        host.apply(RetainedUpdate::Objects(edits))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(crate) fn validate_fixed_layout(previous: &Frame, next: &Frame) -> Result<(), String> {
    if previous.objects.len() != next.objects.len() {
        return Err(format!(
            "retained scene object count changed from {} to {}",
            previous.objects.len(),
            next.objects.len()
        ));
    }
    for (index, (before, after)) in previous.objects.iter().zip(&next.objects).enumerate() {
        if before.kind != after.kind
            || before.size != after.size
            || before.rgb != after.rgb
            || before.finish != after.finish
        {
            return Err(format!(
                "retained scene object {index} changed fixed geometry or material"
            ));
        }
    }
    Ok(())
}

fn position_edits(host: &RetainedHost, frame: &Frame) -> Result<Vec<SceneObjectEdit>, String> {
    frame
        .objects
        .iter()
        .enumerate()
        .map(|(index, shape)| {
            let id = object_id(index);
            let existing = host
                .object(id)
                .ok_or_else(|| format!("retained scene object {index} is missing"))?;
            if existing.transform().position_millimeters == shape.pos.map(i64::from) {
                return Ok(None);
            }
            Ok(Some(SceneObjectEdit::Replace {
                id,
                object: SceneObject::new(
                    SceneTransform::from_basis(
                        shape.pos.map(i64::from),
                        existing.transform().basis_millionths,
                    ),
                    existing.mesh(),
                    existing.material(),
                ),
            }))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|edits| edits.into_iter().flatten().collect())
}

fn object_id(shape_index: usize) -> ObjectId {
    ObjectId(u64::try_from(shape_index).expect("shape index fits the host address space"))
}

fn scene_objects(
    shapes: &[Shape],
    meshes: &std::collections::HashMap<primitives::PrimitiveKey, MeshHandle>,
    materials: &std::collections::HashMap<materials::MaterialKey, MaterialHandle>,
) -> Result<Vec<SceneObject>, String> {
    shapes
        .iter()
        .map(|shape| {
            let primitive = primitives::PrimitiveKey::for_shape(shape)?;
            let material = materials::MaterialKey::for_shape(shape);
            let mesh = meshes
                .get(&primitive)
                .copied()
                .ok_or_else(|| "primitive mesh catalog is incomplete".to_owned())?;
            let material = materials
                .get(&material)
                .copied()
                .ok_or_else(|| "material catalog is incomplete".to_owned())?;
            Ok(SceneObject::new(
                SceneTransform::from_uniform_scale(shape.pos.map(i64::from), 1_000_000),
                mesh,
                material,
            ))
        })
        .collect()
}
