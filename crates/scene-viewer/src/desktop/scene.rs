//! Reusable scene API for authored CPU geometry, PBR resources, lighting and cameras.

mod camera;
mod lighting;
#[cfg(test)]
mod tests;

pub use worldrunner_render_plan::primitives::{Kind, Material, Primitive, Texture};
use worldrunner_render_plan::{
    MaterialHandle, RenderScene, SceneGeometry, SceneObject, SceneParts, SceneTransform,
};

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Camera {
    pub eye: [i32; 3],
    pub target: [i32; 3],
    pub fov: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Object {
    pub mesh: u32,
    pub material: u32,
    pub pos: [i32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointLight {
    pub pos: [i32; 3],
    pub tint: [u32; 3],
    pub intensity: u32,
    pub range: u32,
    pub specular: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    pub zenith: u32,
    pub horizon: u32,
    pub sun: [i32; 3],
    pub irradiance: u32,
    pub sky: u32,
    pub ground: u32,
    pub occlusion: u32,
    pub radius: u32,
    pub shadow_extent: u32,
}

/// Checks a frame's camera and references into the initial resource catalogs.
pub fn validate(
    frame: &crate::desktop::Frame,
    mesh_count: usize,
    material_count: usize,
) -> Result<(), String> {
    camera::setup(frame.camera)?;
    for (index, object) in frame.objects.iter().enumerate() {
        if usize::try_from(object.mesh).map_or(true, |mesh| mesh >= mesh_count) {
            return Err(format!(
                "scene object {index} references missing mesh {}",
                object.mesh
            ));
        }
        if usize::try_from(object.material).map_or(true, |material| material >= material_count) {
            return Err(format!(
                "scene object {index} references missing material {}",
                object.material
            ));
        }
    }
    Ok(())
}

/// Builds a retained scene from the one-time setup catalogs and initial frame.
pub fn create(
    frame: &crate::desktop::Frame,
    title: &str,
    width: u32,
    height: u32,
) -> Result<crate::RetainedHost, String> {
    validate(frame, frame.setup.meshes.len(), frame.setup.materials.len())?;
    let meshes = frame
        .setup
        .meshes
        .iter()
        .copied()
        .map(worldrunner_render_plan::primitives::mesh)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let resources = worldrunner_render_plan::primitives::resources(&frame.setup.materials)
        .map_err(|e| e.to_string())?;
    let objects = frame.objects.iter().map(scene_object).collect();
    let camera = camera::setup(frame.camera)?;
    let effects = lighting::effects(
        frame.setup.environment,
        camera.lens,
        !frame.setup.lights.is_empty(),
    )?;
    let local_lights = lighting::local_lights(&frame.setup.lights)?;
    let mut scene = RenderScene::new(SceneParts {
        resources,
        geometry: SceneGeometry::new(meshes, objects).map_err(|error| error.to_string())?,
        terrain: None,
        effects,
    })
    .map_err(|error| error.to_string())?;
    if !local_lights.as_slice().is_empty() {
        scene = scene
            .with_local_lights(local_lights)
            .map_err(|error| error.to_string())?;
    }
    let options = camera::viewer_options(
        title,
        [width, height],
        camera,
        frame.setup.environment.shadow_extent,
    );
    crate::RetainedHost::new(scene, options).map_err(|error| error.to_string())
}

/// Applies camera and object changes while preserving the initial resource tables.
pub fn update(
    host: &mut crate::RetainedHost,
    previous: &crate::desktop::Frame,
    next: &crate::desktop::Frame,
) -> Result<(), String> {
    let camera = camera::setup(next.camera)?;
    let edits = object_edits(previous, next)?;
    if !edits.is_empty() {
        host.apply(crate::RetainedUpdate::Objects(edits))
            .map_err(|error| error.to_string())?;
    }
    if previous.camera != next.camera {
        host.apply(crate::RetainedUpdate::Camera {
            pose: camera.pose,
            lens: camera.lens,
            convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        })
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn scene_object(item: &Object) -> SceneObject {
    SceneObject::new(
        SceneTransform::from_uniform_scale(item.pos.map(i64::from), 1_000_000),
        worldrunner_render_plan::MeshHandle::from_raw(item.mesh),
        MaterialHandle::from_raw(item.material),
    )
}

fn object_edits(
    previous: &crate::desktop::Frame,
    next: &crate::desktop::Frame,
) -> Result<Vec<crate::SceneObjectEdit>, String> {
    let mut edits = Vec::new();
    for (index, before) in previous.objects.iter().enumerate() {
        let id = object_id(index)?;
        match next.objects.get(index) {
            Some(after) if before == after => {}
            Some(after) => edits.push(crate::SceneObjectEdit::Replace {
                id,
                object: scene_object(after),
            }),
            None => edits.push(crate::SceneObjectEdit::Remove(id)),
        }
    }
    for (index, item) in next.objects.iter().enumerate().skip(previous.objects.len()) {
        edits.push(crate::SceneObjectEdit::Add {
            id: object_id(index)?,
            object: scene_object(item),
        });
    }
    Ok(edits)
}

fn object_id(index: usize) -> Result<crate::ObjectId, String> {
    u64::try_from(index)
        .map(crate::ObjectId)
        .map_err(|_| "scene contains too many objects".to_owned())
}
