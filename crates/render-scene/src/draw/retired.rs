use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_gpu::submission::SubmissionAuthority;

use super::mesh_arena::GpuMesh;
use wgpu::Texture;

#[derive(Debug)]
pub(super) struct RetiredResources {
    authority: SubmissionAuthority,
    textures: Vec<(u64, Tracked<Texture>)>,
    meshes: Vec<(u64, GpuMesh)>,
}

impl RetiredResources {
    pub(super) fn new(authority: SubmissionAuthority) -> Self {
        Self {
            authority,
            textures: Vec::new(),
            meshes: Vec::new(),
        }
    }

    pub(super) fn retire_texture(&mut self, serial: u64, texture: Tracked<Texture>) {
        self.textures.push((serial, texture));
    }

    pub(super) fn retire_mesh(&mut self, serial: u64, mesh: GpuMesh) {
        self.meshes.push((serial, mesh));
    }

    pub(super) fn newest_serial(&self) -> Option<u64> {
        self.textures
            .iter()
            .map(|(serial, _)| *serial)
            .chain(self.meshes.iter().map(|(serial, _)| *serial))
            .max()
    }

    pub(super) fn collect(&mut self, completed: u64) {
        self.textures.retain(|(serial, _)| *serial > completed);
        self.meshes.retain(|(serial, _)| *serial > completed);
    }

    pub(super) fn authority(&self) -> &SubmissionAuthority {
        &self.authority
    }
}
