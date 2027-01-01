use super::{
    AtomicCell, BindGroup, Buffer, BufferUsages, Device, DrawError, GpuMesh, GpuTerrain, Instances,
    MeshArena, MeshSelection, PreparedScene, RenderScene, Retained, Sampler, SceneGpu,
    ScenePipelines, SubmissionAuthority, Texture, TextureView, admission, blend_summary,
    caster_edits, celestial, compaction, contact, decals, local_lights, mesh_arena, object_runtime,
    overlay, pass_statistics, prepared_objects, programs, resources, retired, selection_reuse,
    source_environment, statistics, upload_buffer, upload_textures, water_bodies,
};
use crate::object::prepared::declared::DeclaredUnpack;
use crate::upload::placeholder_with_view;

fn upload_skin_palette(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    palette: &crate::skinning::ScenePalette,
) -> Result<Option<worldrunner_render_gpu::census::Tracked<Buffer>>, DrawError> {
    // Written in place when the host updates a pose.
    (!palette.is_empty())
        .then(|| {
            upload_buffer(
                device,
                census,
                "scene skin palette",
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
                palette.bytes(),
            )
        })
        .transpose()
        .map_err(DrawError::from)
}

fn upload_scene_materials(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    scene: &RenderScene,
    views: &[TextureView],
    placeholder: &TextureView,
    heights: &worldrunner_render_gpu::census::Tracked<Buffer>,
) -> Result<resources::MaterialUpload, DrawError> {
    resources::upload_materials(
        device,
        census,
        scene,
        &resources::MaterialBindings {
            views,
            placeholder,
            heights,
        },
    )
}

fn material_sampler(device: &Device) -> Sampler {
    device.create_sampler(&crate::upload::material_sampler_descriptor(
        worldrunner_render_plan::TextureAnisotropy::default(),
    ))
}

fn upload_sky(
    device: &Device,
    authority: &SubmissionAuthority,
    scene: &RenderScene,
    pipelines: &ScenePipelines,
    views: &[TextureView],
    white: &TextureView,
) -> Result<Option<crate::sky::Sky>, DrawError> {
    crate::sky::Sky::upload(device, scene, pipelines, views, white, authority)
        .map_err(source_environment::refusal)
}

struct UploadBase {
    prepared: PreparedScene,
    contact_heights: worldrunner_render_gpu::census::Tracked<Buffer>,
    textures: Vec<worldrunner_render_gpu::census::Tracked<Texture>>,
    placeholder: worldrunner_render_gpu::census::Tracked<Texture>,
    placeholder_view: TextureView,
    views: Vec<TextureView>,
    sampler: Sampler,
    material_uniforms: Vec<worldrunner_render_gpu::census::Tracked<Buffer>>,
    arena: MeshArena,
    meshes: Vec<GpuMesh>,
    objects: crate::object::prepared::PreparedObjects,
}

struct UploadParts {
    resource_counters: statistics::ResourceCounters,
    mesh_selection: Vec<MeshSelection>,
    terrain_surface_replaced: bool,
    retained: Retained,
    arena: MeshArena,
    meshes: Vec<GpuMesh>,
    objects: crate::object::prepared::PreparedObjects,
    terrain: Option<GpuTerrain>,
    decals: decals::Decals,
    frame_slots: Vec<resources::FrameSlot>,
    frame_buffer: worldrunner_render_gpu::census::Tracked<Buffer>,
    frame_group: BindGroup,
    instances: Instances,
    celestial: Option<crate::sky::meshes::Meshes>,
    sky: Option<crate::sky::Sky>,
    post: worldrunner_render_post::HdrPostSettings,
    water_inputs: Vec<[Option<TextureView>; 3]>,
}

fn prepare_upload(
    device: &Device,
    authority: &SubmissionAuthority,
    prepared: PreparedScene,
    pipelines: &ScenePipelines,
    previous: Option<&SceneGpu>,
) -> Result<(UploadParts, RenderScene), DrawError> {
    let base = prepare_upload_base(device, authority, prepared, pipelines)?;
    finish_upload_parts(device, authority, base, pipelines, previous)
}

fn prepare_upload_base(
    device: &Device,
    authority: &SubmissionAuthority,
    prepared: PreparedScene,
    pipelines: &ScenePipelines,
) -> Result<UploadBase, DrawError> {
    prepared.validate_device(device, pipelines)?;
    let storage = prepared.resident_allocations().merged();
    admission::admit(device, authority.census(), &storage)?;
    let contact_heights = contact::height_buffer(device, authority.census(), &prepared.contact)?;
    let (textures, views) = upload_textures(device, authority, &prepared.textures)?;
    let (placeholder, placeholder_view) = placeholder_with_view(device, authority)?;
    let sampler = material_sampler(device);
    let (material_uniforms, material_imports) = upload_scene_materials(
        device,
        authority.census(),
        &prepared.scene,
        &views,
        &placeholder_view,
        &contact_heights,
    )?;
    let arena = MeshArena::new(mesh_arena::MAX_CHUNK_BYTES.min(device.limits().max_buffer_size));
    let unpack = DeclaredUnpack::new(device, authority.census(), &prepared.scene)?;
    let meshes = arena.upload(
        device,
        authority.census(),
        &prepared.meshes,
        |mesh, level| unpack.slot(mesh, level).map(|(offset, _)| offset),
    )?;
    let palette = upload_skin_palette(device, authority.census(), &prepared.palette)?;
    let objects = prepared_objects(
        unpack,
        authority,
        (material_imports, palette),
        &prepared.scene,
        pipelines,
    );
    Ok(UploadBase {
        prepared,
        contact_heights,
        textures,
        placeholder,
        placeholder_view,
        views,
        sampler,
        material_uniforms,
        arena,
        meshes,
        objects,
    })
}

fn finish_upload_parts(
    device: &Device,
    authority: &SubmissionAuthority,
    mut base: UploadBase,
    pipelines: &ScenePipelines,
    previous: Option<&SceneGpu>,
) -> Result<(UploadParts, RenderScene), DrawError> {
    let terrain =
        resources::upload_terrain(device, authority, &base.prepared, &base.sampler, previous)?;
    let (decals, frame_slots) =
        decals::Decals::allocate(device, authority, &base.prepared, pipelines.frame_layout())?;
    let (celestial, sky) = upload_celestial_and_sky(device, authority, &base, pipelines)?;
    let post = resources::post_settings(&base.prepared.scene)?;
    let water_inputs = crate::water::surface::inputs(&base.prepared.scene, &base.views);
    let instances = Instances::new(&base.prepared.scene)
        .tracking_previous(pipelines.writes_velocity())
        .counted(authority.census().clone());
    let retained = retained_upload(
        base.contact_heights,
        base.textures,
        base.placeholder,
        base.sampler,
        base.material_uniforms,
    );
    let frame_buffer = frame_slots[0].0.clone();
    let frame_group = frame_slots[0].1.group.clone();
    let resource_counters = statistics::ResourceCounters::new(&base.prepared);
    let mesh_selection = std::mem::take(&mut base.prepared.selection);
    let scene = base.prepared.scene;
    Ok((
        UploadParts {
            resource_counters,
            mesh_selection,
            terrain_surface_replaced: base.prepared.terrain_surface_replaced,
            retained,
            arena: base.arena,
            meshes: base.meshes,
            objects: base.objects,
            terrain,
            decals,
            frame_slots,
            frame_buffer,
            frame_group,
            instances,
            celestial,
            sky,
            post,
            water_inputs,
        },
        scene,
    ))
}

fn upload_celestial_and_sky(
    device: &Device,
    authority: &SubmissionAuthority,
    base: &UploadBase,
    pipelines: &ScenePipelines,
) -> Result<(Option<crate::sky::meshes::Meshes>, Option<crate::sky::Sky>), DrawError> {
    let celestial = celestial::upload(
        device,
        authority,
        &base.prepared.scene,
        pipelines,
        &base.meshes,
    )?;
    let sky = upload_sky(
        device,
        authority,
        &base.prepared.scene,
        pipelines,
        &base.views,
        &base.placeholder_view,
    )?;
    Ok((celestial, sky))
}

fn retained_upload(
    contact_heights: worldrunner_render_gpu::census::Tracked<Buffer>,
    textures: Vec<worldrunner_render_gpu::census::Tracked<Texture>>,
    placeholder: worldrunner_render_gpu::census::Tracked<Texture>,
    sampler: Sampler,
    material_uniforms: Vec<worldrunner_render_gpu::census::Tracked<Buffer>>,
) -> Retained {
    Retained {
        contact_heights,
        textures,
        lent_textures: parking_lot::RwLock::new(None),
        lent_meshes: parking_lot::RwLock::new(None),
        placeholder,
        sampler,
        material_uniforms,
    }
}

impl SceneGpu {
    /// Uploads every texture, material, mesh and placement of one CPU-prepared scene, sharing
    /// unchanged streamed chunk buffers with `previous`, the preceding retained generation.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for unsupported profiles or GPU upload constraints.
    pub fn upload(
        device: &Device,
        authority: &SubmissionAuthority,
        prepared: PreparedScene,
        pipelines: &ScenePipelines,
        previous: Option<&Self>,
    ) -> Result<Self, DrawError> {
        let (parts, scene) = prepare_upload(device, authority, prepared, pipelines, previous)?;
        assemble_scene_gpu(device, authority, parts, &scene, previous)
    }
}

fn committed_frame_group<T>(binding: T) -> std::sync::Arc<parking_lot::RwLock<T>> {
    std::sync::Arc::new(parking_lot::RwLock::new(binding))
}

fn assemble_scene_gpu(
    device: &Device,
    authority: &SubmissionAuthority,
    parts: UploadParts,
    scene: &RenderScene,
    previous: Option<&SceneGpu>,
) -> Result<SceneGpu, DrawError> {
    let gpu = build_scene_gpu(device, authority, parts, previous, scene);
    gpu.finish_upload(device, authority, scene)
}

fn build_scene_gpu(
    device: &Device,
    authority: &SubmissionAuthority,
    parts: UploadParts,
    previous: Option<&SceneGpu>,
    scene: &RenderScene,
) -> SceneGpu {
    SceneGpu {
        device: device.clone(),
        census: authority.census().clone(),
        pass_counters: pass_statistics::PassCounters::default(),
        effect_statistics: std::sync::Arc::default(),
        resource_counters: parts.resource_counters,
        decal_counts: std::sync::Arc::default(),
        committed_frame_group: committed_frame_group(parts.decals.binding()),
        decals: parts.decals,
        celestial: parts.celestial,
        deferred: None,
        declared_resources: None,
        declared_programs: None,
        declared_route: None,
        sky: parts.sky,
        casters: caster_edits::CasterEdits::default(),
        post: parts.post,
        ssr: scene.effects().and_then(|effects| effects.ssr()).copied(),
        ssao: scene.effects().and_then(|effects| effects.ssao()).copied(),
        water: water_bodies(scene),
        water_inputs: parts.water_inputs,
        frame_buffer: parts.frame_buffer,
        frame_group: parts.frame_group,
        frame_slots: parts.frame_slots,
        local_lights: local_lights::PackedLights::new(scene.local_lights()),
        light_capture: std::sync::Weak::new(),
        objects: parts.objects,
        arena: parts.arena,
        meshes: parts.meshes,
        mesh_selection: parts.mesh_selection,
        instances: parts.instances,
        frame: std::sync::Arc::new(crossbeam_utils::atomic::AtomicCell::new(None)),
        drawing_frame: parking_lot::RwLock::new(None),
        instance_history: std::sync::Arc::default(),
        views: Default::default(),
        caster_fits: selection_reuse::CasterFits::default(),
        drawn_pair_memo: parking_lot::RwLock::default(),
        blend_summary: blend_summary::BlendSummary::default(),
        sink_scratch: object_runtime::ScratchPool::default(),
        placement_rows: parking_lot::RwLock::default(),
        tasks: worldrunner_jobs::JobSystem::shared(),
        gather: compaction::Shared::default(),
        terrain: parts.terrain,
        terrain_surface_replaced: AtomicCell::new(parts.terrain_surface_replaced),
        indirect_draws: AtomicCell::new(authority.supports_indirect_draws()),
        #[cfg(test)]
        cascade_culling: AtomicCell::new(true),
        overlay: previous.and_then(|gpu| gpu.overlay.clone()),
        overlay_lineage: overlay::lineage(device, authority, previous),
        dynamic: crate::dynamic::DynamicGpu::default(),
        player: programs::PlayerWork::default(),
        unlit: crate::dynamic::UnlitRuntime::default(),
        retained: parts.retained,
        retired: retired::RetiredResources::new(authority.clone()),
    }
}
