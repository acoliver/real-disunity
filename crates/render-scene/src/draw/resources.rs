use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_gpu::configuration::AllocationScope;
use worldrunner_render_program::runtime::ImportTable;

use crate::object::prepared::LentMaterial;

use super::BindGroup;
use super::BindGroupLayout;
use super::Buffer;
use super::BufferUsages;
use super::Device;
use super::DrawError;
use super::FRAME_UNIFORM_BYTES;
use super::GpuLod;
use super::GpuTerrain;
use super::RenderScene;
use super::Sampler;
use super::TerrainUniformState;
use super::Texture;
use super::TextureHandle;
use super::TextureView;
use super::TextureViewDescriptor;
use super::upload_palette_array;
use super::upload_texture;
use super::upload_type_grid;
use worldrunner_render_gpu::resource::upload_buffer;
use worldrunner_render_gpu::submission::SubmissionAuthority;

pub(crate) type FrameSlot = (Tracked<Buffer>, BindGroup);
type AllocatedFrameSlots = (Vec<FrameSlot>, Tracked<Buffer>);

pub(super) fn allocate_frame_slots(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    layout: &BindGroupLayout,
) -> Result<AllocatedFrameSlots, worldrunner_render_gpu::census::MemoryRefusal> {
    let zero_lights = super::local_lights::zero_buffer(device, census)?;
    let slots = (0..3)
        .map(|_| {
            let buffer = upload_buffer(
                device,
                census,
                "frame slot uniform",
                BufferUsages::UNIFORM | BufferUsages::COPY_SRC,
                &[0u8; FRAME_UNIFORM_BYTES],
            )?;
            let group = super::decals::empty_group_with_lights(
                device,
                census,
                layout,
                &buffer,
                &zero_lights,
            )
            .map_err(|error| match error {
                super::DrawError::Memory(refusal) => refusal,
                other => panic!("empty decal group: {other:?}"),
            })?;
            Ok::<_, worldrunner_render_gpu::census::MemoryRefusal>((buffer, group))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((slots, zero_lights))
}

/// Resolves one validated handle to its table index.
///
/// `RenderScene::validate` has already proven every handle addresses its
/// table, so this cannot fail. It is a checked conversion regardless, because
/// an `as` cast would silently yield a wrong index on a target where `usize`
/// is narrower than the handle, and a wrong index samples the wrong texture.
pub(super) fn table_index(handle: TextureHandle) -> usize {
    usize::try_from(handle.raw()).expect("a validated handle indexes its table")
}

/// Uploads every scene texture and creates a view of each.
pub(super) fn upload_textures(
    device: &Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    prepared: &[crate::texture::OwnedPreparedTexture],
) -> Result<(Vec<Tracked<Texture>>, Vec<TextureView>), DrawError> {
    let mut textures = Vec::new();
    let mut views = Vec::new();
    for texture in prepared {
        let prepared = texture.as_prepared();
        let mut uploaded = upload_scene_texture(device, authority, &prepared)?;
        if let Some(request) = prepared
            .cube()
            .and_then(worldrunner_render_plan::SceneSpecularCube::preparation)
        {
            uploaded = super::source_environment::filter(device, authority, &uploaded, request)?;
        }
        views.push(uploaded.create_view(&TextureViewDescriptor::default()));
        textures.push(uploaded);
    }
    Ok((textures, views))
}

/// Uploads one scene texture, reporting a device that cannot create it as a typed error. The
/// scope covers the creation, which is where a device out of memory fails; the writes of the
/// texels go through the submission authority.
fn upload_scene_texture(
    device: &Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    prepared: &crate::texture::PreparedTexture<'_>,
) -> Result<Tracked<Texture>, DrawError> {
    let scope = AllocationScope::new(device);
    let created = upload_texture(device, authority, prepared);
    scope
        .finish()
        .map_err(|error| DrawError::DeviceAllocation {
            label: "scene material texture",
            bytes: prepared.payload_bytes(),
            reason: error.to_string(),
        })?;
    Ok(created?)
}

/// What every material's imports share, as opposed to its own maps.
#[derive(Clone, Copy)]
pub(super) struct MaterialBindings<'a> {
    pub(super) views: &'a [TextureView],
    pub(super) placeholder: &'a TextureView,
    pub(super) heights: &'a Tracked<Buffer>,
}

/// What one material's imports read besides the material and its own uniform.
pub(super) struct GroupInputs<'a> {
    pub(super) placeholder: &'a TextureView,
    pub(super) heights: &'a Tracked<Buffer>,
    /// The view of one scene texture. Views are reference counted, so a lookup is cheap.
    pub(super) view: &'a dyn Fn(TextureHandle) -> TextureView,
}

/// Lends one material's maps, its uniform and the shared contact heights to the program runtime
/// as the table its prepared set is made from, filling absent maps with the placeholder.
pub(super) fn material_imports(
    inputs: &GroupInputs<'_>,
    material: &worldrunner_render_plan::SceneMaterial,
    uniform: &Tracked<Buffer>,
    sampler: &Sampler,
) -> ImportTable {
    let optional = |handle: Option<TextureHandle>| {
        handle.map_or_else(
            || inputs.placeholder.clone(),
            |handle| (inputs.view)(handle),
        )
    };
    let bound = [
        (inputs.view)(material.albedo()),
        optional(material.normal()),
        optional(material.roughness_metallic()),
        optional(material.ambient_occlusion()),
        optional(material.self_illumination()),
    ];
    let atlas = material.impostor();
    let extra = [
        optional(atlas.and_then(|a| a.relief().map(|v| v.0))),
        optional(atlas.and_then(worldrunner_render_plan::SceneImpostor::borders)),
        optional(
            material
                .features()
                .and_then(|f| f.wind)
                .and_then(worldrunner_render_plan::SceneWind::field)
                .map(worldrunner_render_plan::ScenePlanarWindField::texture),
        ),
    ];
    let maps = [&bound[0], &bound[1], &bound[2], &bound[3], &bound[4]];
    let extra = [&extra[0], &extra[1], &extra[2]];
    crate::object::prepared::imports(
        &crate::object::prepared::MaterialViews { maps, extra },
        uniform,
        sampler,
        inputs.heights,
    )
}

/// Uploads the uniform buffer of each material and makes the program runtime's imports of it,
/// filling absent maps with the placeholder.
pub(super) fn upload_materials(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    scene: &RenderScene,
    bindings: &MaterialBindings<'_>,
) -> Result<MaterialUpload, DrawError> {
    let views = bindings.views;
    let lookup = |handle: TextureHandle| views[table_index(handle)].clone();
    let inputs = GroupInputs {
        placeholder: bindings.placeholder,
        heights: bindings.heights,
        view: &lookup,
    };
    let mut samplers = crate::sampling::MaterialSamplers::default();
    let mut uniforms = Vec::new();
    let mut tables = Vec::new();
    for material in scene.resources().materials() {
        let bytes: [u8; crate::pipeline::MATERIAL_UNIFORM_BYTES] =
            super::fade::uniform(scene, material)
                .try_into()
                .expect("one material uniform");
        let uniform = upload_buffer(device, census, "material", BufferUsages::UNIFORM, &bytes)?;
        let sampler = samplers.get(device, material);
        tables.push(LentMaterial {
            table: material_imports(&inputs, material, &uniform, sampler),
            uniform: bytes,
            alpha_mode: material.alpha_mode(),
        });
        uniforms.push(uniform);
    }
    Ok((uniforms, tables))
}

/// Each material's uniform buffer and program imports.
pub(super) type MaterialUpload = (Vec<Tracked<Buffer>>, Vec<LentMaterial>);

/// Builds the single terrain draw: its mesh, its uniform and its bind group.
///
/// Terrain used to enter as ordinary geometry, one mesh per material, and that
/// is exactly what produced the material mosaic this replaces. It now has a
/// path of its own because it needs state no object needs: the type grid, the
/// palette arrays and the surface table the fragment shader blends through.
///
/// Returns `None` for a scene without terrain rather than an empty draw, so a
/// terrainless scene costs no pipeline switch.
pub(super) fn upload_terrain(
    device: &Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    upload: &super::PreparedScene,
    sampler: &Sampler,
    previous: Option<&super::SceneGpu>,
) -> Result<Option<GpuTerrain>, DrawError> {
    let scene = &upload.scene;
    let Some(shared) = scene.shared_terrain() else {
        return Ok(None);
    };
    let terrain = shared.as_ref();
    let prepared = upload
        .terrain
        .as_ref()
        .expect("prepared terrain matches scene");
    let mesh = &prepared.mesh;
    let uniform = &prepared.uniform;

    // The grid goes up at full resolution regardless of the stride the mesh was
    // built at. That is the entire point: the geometry may be decimated because
    // a vertex per sample is unaffordable, but the material authority must not
    // be, or the fragment blend would be reading a grid already coarsened by
    // exactly the process it exists to correct.
    let grid = upload_type_grid(
        device,
        authority,
        terrain.columns(),
        terrain.rows(),
        terrain.surface_indices(),
    )?;
    let palettes = upload_palettes(device, authority, &prepared.palettes)?;

    // The uniform buffer is built here rather than inside the bind group so
    // that helper takes only the resources it wires together, and so the
    // buffer's lifetime is visibly the caller's.
    let uniform_buffer = terrain_uniform_buffer(device, authority.census(), uniform)?;
    let source_planes = crate::terrain::planes::HeightfieldPlanes::new(terrain);
    let instances = terrain_instances(device, authority.census(), &source_planes.chunks)?;
    let planes = crate::terrain::planes::upload(device, authority.census(), &source_planes.bytes)?;
    // The compositor declares the game's surface after upload. Keep the source on the CPU until
    // that declaration decides whether a camera pass reads its GPU copies.
    let layered = None;
    let resources = std::sync::Arc::new(crate::terrain::prepared::Resources {
        uniform: uniform_buffer.clone(),
        planes: planes.clone(),
        sampler: sampler.clone(),
        grid_view: grid.create_view(&TextureViewDescriptor::default()),
        grid: grid.clone(),
        // The dimension is stated because a palette of one surface would otherwise get a plain
        // 2D view.
        palettes: palettes
            .iter()
            .map(|texture| {
                let view = texture.create_view(&TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..TextureViewDescriptor::default()
                });
                (texture.clone(), view)
            })
            .collect(),
        layered: parking_lot::RwLock::new(layered),
        scene: shared.clone(),
    });
    let (lod, streaming) = terrain_geometry(device, authority, scene, mesh, previous)?;
    Ok(Some(GpuTerrain {
        resources,
        prepared: crate::terrain::prepared::PreparedTerrain::default(),
        authority: authority.clone(),
        page_bounds: page_bounds(terrain),
        page_elevation: prepared.elevation,
        pages: parking_lot::RwLock::default(),
        page_setup: terrain
            .page_policy()
            .map(crate::terrain::pages::scene::PageSetup::from_policy),
        bounds: prepared.bounds,
        lod,
        streaming,
        instances,
        layered: prepared.layered.clone(),
    }))
}
fn terrain_geometry(
    device: &Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    scene: &RenderScene,
    mesh: &crate::terrain::TerrainMesh,
    previous: Option<&super::SceneGpu>,
) -> Result<(Option<GpuLod>, Option<super::streaming::Streaming>), DrawError> {
    let terrain = scene.terrain().expect("terrain");
    let reused = previous
        .and_then(|gpu| gpu.terrain.as_ref())
        .and_then(|gpu| gpu.streaming.as_ref())
        .and_then(|old| super::streaming::Streaming::replacement(scene.clone(), old));
    if let Some(streaming) = reused {
        Ok((None, Some(streaming)))
    } else {
        let lod = terrain_lod(device, authority.census(), mesh)?;
        let streaming = terrain
            .streaming_policy()
            .map(|_| super::streaming::Streaming::new(scene.clone(), lod.clone(), authority));
        Ok((streaming.is_none().then_some(lod), streaming))
    }
}

/// Uploads the three palette array textures, one layer per deduplicated surface.
///
/// The layer order is the order [`TerrainUniformState`] assigned, and it must
/// stay so: the surface table stores each surface's layer as an index into
/// these arrays, so reordering here would leave every surface sampling some
/// other surface's texture.
///
/// The scene textures these layers name have already been uploaded once as
/// plain 2D textures for the object path. They are prepared and uploaded a
/// second time here because an array texture cannot be assembled from separate
/// texture objects; the duplication is in GPU memory, not in the decode result.
pub(super) fn upload_palettes(
    device: &Device,
    writer: &SubmissionAuthority,
    prepared: &[Vec<crate::texture::OwnedPreparedTexture>; 3],
) -> Result<Vec<Tracked<Texture>>, DrawError> {
    let labels = [
        "terrain-palette-albedo",
        "terrain-palette-normal",
        "terrain-palette-rough-metal",
    ];
    prepared
        .iter()
        .zip(labels)
        .map(|(layers, label)| {
            upload_palette_array(
                device,
                writer,
                label,
                &layers
                    .iter()
                    .map(crate::texture::OwnedPreparedTexture::as_prepared)
                    .collect::<Vec<_>>(),
            )
            .map_err(DrawError::from)
        })
        .collect()
}

fn page_bounds(terrain: &worldrunner_render_plan::SceneTerrain) -> [f32; 4] {
    use crate::geometry::millimeter_to_meter;
    let spacing = i64::from(terrain.sample_spacing_millimeters());
    [
        millimeter_to_meter(terrain.origin_east_millimeters()),
        millimeter_to_meter(terrain.origin_north_millimeters()),
        millimeter_to_meter(i64::from(terrain.columns() - 1) * spacing),
        millimeter_to_meter(i64::from(terrain.rows() - 1) * spacing),
    ]
}

fn terrain_uniform_buffer(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    uniform: &TerrainUniformState,
) -> Result<Tracked<Buffer>, DrawError> {
    Ok(upload_buffer(
        device,
        census,
        "terrain uniform",
        BufferUsages::UNIFORM,
        uniform.bytes(),
    )?)
}

pub(super) fn page_elevation(terrain: &worldrunner_render_plan::SceneTerrain) -> [f32; 2] {
    let heights = terrain.heights_millimeters();
    [
        *heights.iter().min().expect("terrain heights"),
        *heights.iter().max().expect("terrain heights"),
    ]
    .map(|height| crate::geometry::millimeter_to_meter(i64::from(height)))
}

pub(super) fn post_settings(
    scene: &RenderScene,
) -> Result<worldrunner_render_post::HdrPostSettings, crate::frame::FrameError> {
    scene
        .effects()
        .map(crate::post::settings)
        .transpose()
        .map_err(|_| crate::frame::FrameError::UnsupportedEffect("post settings"))
        .map(Option::unwrap_or_default)
}

fn terrain_lod(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    mesh: &crate::terrain::TerrainMesh,
) -> Result<GpuLod, DrawError> {
    Ok(GpuLod {
        vertices: upload_buffer(
            device,
            census,
            "terrain vertices",
            BufferUsages::VERTEX,
            &mesh.vertices,
        )?,
        indices: upload_buffer(
            device,
            census,
            "terrain indices",
            BufferUsages::INDEX,
            &mesh.indices,
        )?,
        index_count: mesh.index_count,
        _counted: None,
    })
}

fn terrain_instances(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    chunks: &std::collections::BTreeMap<crate::terrain::streaming::TerrainChunk, u32>,
) -> Result<Tracked<Buffer>, DrawError> {
    let size = crate::terrain::planes::instance_size(chunks.len(), &device.limits())?;
    let mut bytes = vec![0; size];
    for index in chunks.values() {
        let offset =
            usize::try_from(*index).expect("chunk index") * crate::geometry::INSTANCE_BYTES;
        bytes[offset..offset + crate::geometry::INSTANCE_BYTES]
            .copy_from_slice(&crate::terrain::planes::instance_bytes(*index));
    }
    Ok(upload_buffer(
        device,
        census,
        "terrain instance",
        BufferUsages::VERTEX,
        &bytes,
    )?)
}

impl super::SceneGpu {
    pub(super) fn finish_upload(
        mut self,
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        scene: &worldrunner_render_plan::RenderScene,
    ) -> Result<Self, super::DrawError> {
        self.blend_summary.extend(scene.resources().materials());
        self.refresh_blend_summary();
        if let Some(terrain) = &self.terrain {
            terrain.sync_surface(device, self.terrain_surface_replaced.load())?;
        }
        self.flush_instances(device, authority)?;
        Ok(self)
    }
}
