use worldrunner_render_gpu::census::MemoryCensus;
use worldrunner_render_scene::draw::PreparedScene;
use worldrunner_render_scene::shadows::DirectionalShadowSettings;
use worldrunner_render_scene::texture::{TextureTierPolicy, TierChoice};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TextureTiers {
    pub policy: Option<TextureTierPolicy>,
    pub chosen: Option<TierChoice>,
    #[cfg(test)]
    pub memory_override: Option<u64>,
}

impl TextureTiers {
    /// Chooses the tier before the incoming scene allocates anything, so the choice counts
    /// what the scene will hold besides its reducible textures as well as what is resident.
    pub fn apply(
        &self,
        context: &super::GpuContext,
        prepared: &mut PreparedScene,
        shadows: Option<DirectionalShadowSettings>,
        beside: u64,
    ) -> Option<TierChoice> {
        self.policy?;
        #[cfg(test)]
        if let Some(capacity) = self.memory_override {
            context.submission().census().set_capacity(capacity);
        }
        let census = context.submission().census();
        let planned = planned_bytes(prepared, &context.device().limits(), shadows, beside);
        self.apply_to_census(prepared, census, planned)
    }

    /// Chooses the tier against `census`, counting what it holds live and reserved and the
    /// scene's fixed textures and planned bytes as the other bytes.
    pub(super) fn apply_to_census(
        &self,
        prepared: &mut PreparedScene,
        census: &MemoryCensus,
        planned: u64,
    ) -> Option<TierChoice> {
        let memory = census.capacity();
        let held = census.held_bytes();
        self.prepare(prepared, memory, held, planned)
    }

    fn prepare(
        &self,
        prepared: &mut PreparedScene,
        memory: Option<u64>,
        held: u128,
        planned: u64,
    ) -> Option<TierChoice> {
        let policy = self.policy?;
        let resources = prepared.scene().resources();
        // The environment plan already owns every cube output, even an unbound cube.
        let material = |handle: worldrunner_render_plan::TextureHandle| {
            !resources.textures()[handle.raw() as usize].is_specular_cube()
        };
        let mut reducible = resources.reducible_textures().to_vec();
        reducible.retain(|handle| material(*handle));
        let fixed =
            prepared.texture_bytes_where(|handle| material(handle) && !reducible.contains(&handle));
        let other = held + u128::from(fixed) + u128::from(planned);
        Some(
            prepared.apply_texture_tier(Some(policy), memory, other, |handle| {
                reducible.contains(&handle)
            }),
        )
    }
}

/// Bytes the incoming scene allocates besides its textures: its meshes, environment, terrain
/// sources and page pool, the shadow depth map, and `beside`: for a replacement, the renderer
/// generation built while the live one still holds its storage. A scene whose allocations exceed
/// the device limits counts as filling the device.
fn planned_bytes(
    prepared: &PreparedScene,
    limits: &wgpu::Limits,
    shadows: Option<DirectionalShadowSettings>,
    beside: u64,
) -> u64 {
    let scene = prepared
        .resident_bytes_besides_textures(limits)
        .unwrap_or(u64::MAX);
    let depth = shadows.map_or(0, |settings| {
        settings.depth_map_bytes(prepared.scene().effects())
    });
    scene.saturating_add(depth).saturating_add(beside)
}

#[cfg(test)]
pub(super) mod tests;
