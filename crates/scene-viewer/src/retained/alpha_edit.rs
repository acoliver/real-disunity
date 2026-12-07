//! Restores the accepted host state if the renderer refuses the first alpha snapshot.
use super::{BTreeMap, ObjectId, RenderScene, RetainedHost, RetainedUpdate, SceneObject};
use crate::SceneObjectEdit;
use worldrunner_render_plan::{SceneAlphaMode, SceneMesh};

pub(super) struct BeforeEdit {
    scene: RenderScene,
    objects: BTreeMap<ObjectId, SceneObject>,
    stale: bool,
    decals: BTreeMap<u64, worldrunner_render_plan::SceneDecal>,
    camera: (
        super::CameraPose,
        super::SceneCamera,
        worldrunner_camera::ViewConvention,
    ),
}

impl RetainedHost {
    pub(super) fn before_alpha_edit(&self, update: &RetainedUpdate) -> Option<BeforeEdit> {
        let scene = self.scene();
        if !scene
            .effects()
            .and_then(|e| e.ssr())
            .is_some_and(|ssr| ssr.enabled)
        {
            return None;
        }
        let blended = |object: SceneObject| {
            scene
                .geometry()
                .meshes()
                .get(object.mesh().raw() as usize)
                .is_some_and(|mesh| mesh_blends(scene, mesh, object))
        };
        let requests_alpha = match update {
            RetainedUpdate::Add { object, .. } | RetainedUpdate::Replace { object, .. } => {
                blended(*object)
            }
            RetainedUpdate::Objects(edits) => edits.iter().any(|edit| match *edit {
                SceneObjectEdit::Add { object, .. } | SceneObjectEdit::Replace { object, .. } => {
                    blended(object)
                }
                SceneObjectEdit::Remove(_) => false,
            }),
            RetainedUpdate::ReplaceMesh { handle, mesh } => self
                .objects
                .values()
                .copied()
                .any(|object| object.mesh() == *handle && mesh_blends(scene, mesh, object)),
            _ => false,
        };
        if !requests_alpha || self.objects.values().copied().any(blended) {
            return None;
        }
        Some(BeforeEdit {
            scene: scene.clone(),
            objects: self.objects.clone(),
            stale: self.objects_stale,
            decals: self.decals.clone(),
            camera: (
                self.options.pose,
                self.options.camera,
                self.options.camera_convention,
            ),
        })
    }

    pub(crate) fn reject_alpha_edit(&mut self) {
        let mut refused = self.readiness.queue.pop_front().expect("refused edit");
        let checkpoint = refused
            .before_alpha_edit
            .take()
            .expect("first alpha edit checkpoint");
        self.scene = Some(checkpoint.scene);
        self.objects = checkpoint.objects;
        self.objects_stale = checkpoint.stale;
        self.decals = checkpoint.decals;
        (
            self.options.pose,
            self.options.camera,
            self.options.camera_convention,
        ) = checkpoint.camera;
        // Later edits were validated against this generation's speculative tables.
        self.captures.cancel_from(refused.generation);
        self.cancel_preparations();
    }
}

fn mesh_blends(scene: &RenderScene, mesh: &SceneMesh, object: SceneObject) -> bool {
    let blends = |material: worldrunner_render_plan::MaterialHandle| {
        scene
            .resources()
            .materials()
            .get(material.raw() as usize)
            .is_some_and(|material| matches!(material.alpha_mode(), SceneAlphaMode::Blend(_)))
    };
    mesh.lods().iter().any(|lod| match lod.material_slots() {
        Some(slots) => slots.iter().any(|slot| blends(slot.material())),
        None => blends(object.material()),
    })
}
