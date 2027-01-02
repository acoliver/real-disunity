//! The work a scriptable render context records: culling results, and the handles later records
//! of the frame name them by. A handle is an id the script's side issues, nonzero and unused by
//! any record of the frame; the world remembers the ids it was given and forgets them when the
//! frame's work is taken or dropped.
use super::{CameraBuffers, GraphicsError, MaterialId, OffscreenWork, TargetRef};
use crate::{ComponentDesc, ComponentHandle, World, WorldError};

/// Most planes one culling result holds.
pub const MAX_CULL_PLANES: usize = 10;

/// A viewport's components are finite and its width and height are not negative.
fn check_viewport(rect: &[f32; 4]) -> Result<(), WorldError> {
    if !rect.iter().all(|value| value.is_finite()) {
        Err(GraphicsError::NotFinite.into())
    } else if rect[2] < 0.0 || rect[3] < 0.0 {
        Err(GraphicsError::InvalidOffscreen.into())
    } else {
        Ok(())
    }
}

fn check_matrices(view: &[f32; 16], projection: &[f32; 16]) -> Result<(), WorldError> {
    if view.iter().chain(projection).all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(GraphicsError::NotFinite.into())
    }
}

/// A draw's pass is -1 (every pass) or a pass index.
fn check_pass(pass: i32) -> Result<(), WorldError> {
    if pass < -1 {
        Err(GraphicsError::InvalidOffscreen.into())
    } else {
        Ok(())
    }
}

impl World {
    /// Checks a context record; other work is the offscreen list's own to check.
    pub(super) fn check_context(&self, work: &OffscreenWork) -> Result<(), WorldError> {
        match work {
            OffscreenWork::Cull {
                id, camera, planes, ..
            } => {
                self.check_new_handle(*id)?;
                self.check_camera(*camera)?;
                if planes.len() > MAX_CULL_PLANES {
                    return Err(GraphicsError::InvalidOffscreen.into());
                }
                if planes.iter().flatten().any(|value| !value.is_finite()) {
                    return Err(GraphicsError::NotFinite.into());
                }
                Ok(())
            }
            OffscreenWork::SetupCamera {
                camera,
                view,
                projection,
                target,
                buffers,
                ..
            } => self.check_camera_setup(*camera, (view, projection), target, buffers.as_ref()),
            OffscreenWork::SetViewProjection { view, projection } => {
                check_matrices(view, projection)
            }
            OffscreenWork::SetViewport { rect } | OffscreenWork::EnableScissor { rect } => {
                check_viewport(rect)
            }
            OffscreenWork::SetDepthBias { bias, slope_bias } => {
                if bias.is_finite() && slope_bias.is_finite() {
                    Ok(())
                } else {
                    Err(GraphicsError::NotFinite.into())
                }
            }
            other => self.check_draw_context(other),
        }
    }

    fn check_camera_setup(
        &self,
        camera: ComponentHandle,
        (view, projection): (&[f32; 16], &[f32; 16]),
        target: &TargetRef,
        buffers: Option<&CameraBuffers>,
    ) -> Result<(), WorldError> {
        self.check_camera(camera)?;
        check_matrices(view, projection)?;
        if let Some(buffers) = buffers {
            if *target != TargetRef::CameraTarget {
                return Err(GraphicsError::InvalidCameraBuffers.into());
            }
            return buffers
                .colors()
                .iter()
                .chain(&buffers.depth())
                .try_for_each(|id| self.render_texture(*id).map(drop));
        }
        match target {
            TargetRef::Render(id) => self.render_texture(*id).map(drop),
            TargetRef::Temporary(_) | TargetRef::CameraTarget | TargetRef::None => Ok(()),
        }
    }

    fn check_draw_context(&self, work: &OffscreenWork) -> Result<(), WorldError> {
        match work {
            OffscreenWork::DrawMesh {
                mesh,
                matrix,
                material,
                pass,
                block,
                ..
            } => {
                self.check_draw_mesh(*mesh, matrix, *material, *pass)?;
                block
                    .iter()
                    .flat_map(|block| &block.textures)
                    .try_for_each(|(_, slot)| self.check_texture(&slot.texture))
            }
            OffscreenWork::DrawMeshIndirect {
                mesh,
                matrix,
                material,
                pass,
                block,
                args,
                offset,
                ..
            } => {
                self.check_draw_mesh(*mesh, matrix, *material, *pass)?;
                self.check_indirect_args(*args, *offset)?;
                block
                    .iter()
                    .flat_map(|block| &block.textures)
                    .try_for_each(|(_, slot)| self.check_texture(&slot.texture))
            }
            OffscreenWork::DrawMeshBatch {
                mesh,
                material,
                pass,
                batch,
                ..
            } => {
                if *mesh == 0 {
                    return Err(GraphicsError::InvalidOffscreen.into());
                }
                check_pass(*pass)?;
                self.material(*material)?;
                self.check_batch(batch)
            }
            OffscreenWork::DrawProcedural {
                matrix,
                material,
                pass,
                ..
            } => self.check_draw(matrix, *material, *pass),
            OffscreenWork::DrawSkybox {
                mesh,
                material,
                view,
                projection,
            } => self.check_skybox(*mesh, *material, view.as_ref(), projection.as_ref()),
            _ => Ok(()),
        }
    }

    /// Remembers the handle a record issues.
    pub(super) fn note_handle(&mut self, work: &OffscreenWork) {
        match work {
            OffscreenWork::Cull { id, .. } => {
                self.graphics.handles.insert(*id);
            }
            OffscreenWork::CreateRendererList { id, .. } => {
                self.graphics.handles.insert(*id);
                self.graphics.lists.insert(*id);
            }
            _ => {}
        }
    }

    fn check_draw_mesh(
        &self,
        mesh: u64,
        matrix: &[f32; 16],
        material: MaterialId,
        pass: i32,
    ) -> Result<(), WorldError> {
        if mesh == 0 {
            return Err(GraphicsError::InvalidOffscreen.into());
        }
        self.check_draw(matrix, material, pass)
    }

    /// A sky draw names a mesh and a live material, and the matrices it gives are finite.
    fn check_skybox(
        &self,
        mesh: u64,
        material: MaterialId,
        view: Option<&[f32; 16]>,
        projection: Option<&[f32; 16]>,
    ) -> Result<(), WorldError> {
        if mesh == 0 {
            return Err(GraphicsError::InvalidOffscreen.into());
        }
        let active = [0.0; 16];
        check_matrices(view.unwrap_or(&active), projection.unwrap_or(&active))?;
        self.material(material).map(drop)
    }

    /// A draw's pass is -1 (every pass) or a pass index, its matrix is finite and its material
    /// is live.
    fn check_draw(
        &self,
        matrix: &[f32; 16],
        material: MaterialId,
        pass: i32,
    ) -> Result<(), WorldError> {
        check_pass(pass)?;
        if !matrix.iter().all(|value| value.is_finite()) {
            return Err(GraphicsError::NotFinite.into());
        }
        self.material(material).map(drop)
    }

    fn check_new_handle(&self, id: u64) -> Result<(), WorldError> {
        if id == 0 || self.graphics.handles.contains(&id) {
            Err(GraphicsError::InvalidOffscreen.into())
        } else {
            Ok(())
        }
    }

    fn check_camera(&self, camera: ComponentHandle) -> Result<(), WorldError> {
        if matches!(self.component(camera)?.desc, ComponentDesc::Camera(_)) {
            Ok(())
        } else {
            Err(GraphicsError::NotCamera.into())
        }
    }
}
