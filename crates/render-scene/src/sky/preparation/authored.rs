//! Authored reflection cubes use the existing environment installation path.
use super::{EnvironmentPreparation, Integration, PreparationError, PreparedEnvironmentMaps};
use worldrunner_render_gpu::{
    census::{MemoryCensus, ResourceClass},
    configuration::{AllocationBudget, AllocationSet},
    submission::Publications,
};
use worldrunner_render_plan::SceneSpecularCube;

/// Filtering sample count and source LOD policy do not apply to an authored cube.
/// Its prefiltered mip chain is uploaded byte-for-byte; samples still govern generated BRDF integration.
pub fn allocations(
    cube: &SceneSpecularCube,
    settings: EnvironmentPreparation,
) -> Result<AllocationSet, PreparationError> {
    settings.allocations()?;
    if cube.format() != worldrunner_render_plan::SceneSpecularCubeFormat::Bc6hRgbUfloat {
        return Err(PreparationError::Source);
    }
    if cube.size() != settings.cube_size || cube.mip_count() != settings.mip_count {
        return Err(PreparationError::Settings);
    }
    let upload_bytes: u64 = (0..cube.mip_count())
        .map(|mip| {
            let blocks = (cube.size() >> mip).div_ceil(4);
            u64::from((blocks * 16).div_ceil(256) * 256) * u64::from(blocks) * 6
        })
        .sum();
    let mut set = AllocationSet::default();
    set.texture(
        "authored reflections",
        [cube.size(), cube.size(), 6],
        wgpu::TextureFormat::Bc6hRgbUfloat,
        [cube.mip_count(), 1],
        1,
    );
    set.texture(
        "integrated BRDF",
        [settings.lut_size, settings.lut_size, 1],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        1,
    );
    set.buffer("authored reflection staging", upload_bytes, 1);
    set.cpu("authored reflection staging", upload_bytes);
    set.buffer("environment job uniforms", 32, 1);
    Ok(set)
}

pub fn encode(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    encoder: &mut wgpu::CommandEncoder,
    cube: &SceneSpecularCube,
    settings: EnvironmentPreparation,
    budget: AllocationBudget,
) -> Result<PreparedEnvironmentMaps, PreparationError> {
    Publications::for_encoder(encoder)?;
    let required = allocations(cube, settings)?
        .validate(&device.limits())
        .map_err(|_| PreparationError::Budget)?;
    if required > budget.0 {
        return Err(PreparationError::Budget);
    }
    if !device
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    {
        return Err(PreparationError::Source);
    }
    let texture = super::counted_texture(
        (device, census),
        "authored reflections",
        &wgpu::TextureDescriptor {
            label: Some("authored reflections"),
            size: wgpu::Extent3d {
                width: cube.size(),
                height: cube.size(),
                depth_or_array_layers: 6,
            },
            mip_level_count: cube.mip_count(),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bc6hRgbUfloat,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        },
    )?;
    upload((device, census), encoder, &texture, cube)?;
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    });
    let lut = super::counted_texture(
        (device, census),
        "integrated BRDF",
        &super::descriptor(settings.lut_size, 1, 1),
    )?;
    let parameters = Integration::new(device, &view, settings.specular_intensity_micro).dispatch(
        census,
        encoder,
        &lut,
        settings,
        settings.mip_count,
    )?;
    super::recorded_maps(encoder, [texture, lut], settings, vec![parameters])
}

/// Install authored reflection mips and authored BRDF coefficients in the same transaction.
pub fn encode_with_authored_brdf(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    encoder: &mut wgpu::CommandEncoder,
    cube: &SceneSpecularCube,
    settings: EnvironmentPreparation,
    table: super::AuthoredBrdfTable,
    budget: AllocationBudget,
) -> Result<PreparedEnvironmentMaps, PreparationError> {
    let settings = EnvironmentPreparation {
        lut_size: table.view.texture().width(),
        ..settings
    };
    let maps = encode(device, census, encoder, cube, settings, budget)?;
    super::authored_brdf::install(device, encoder, maps, table)
}

/// Where one face and mip sits in the staging bytes.
struct StagedCopy {
    face: u32,
    mip: u32,
    side: u32,
    stride: u32,
    offset: u64,
}

/// The cube's subresources with every row padded to the copy alignment.
fn staged_rows(cube: &SceneSpecularCube) -> (Vec<u8>, Vec<StagedCopy>) {
    let mut bytes = vec![];
    let mut copies = vec![];
    for face in 0..6 {
        for mip in 0..cube.mip_count() {
            let side = (cube.size() >> mip).max(4);
            let row_bytes = side / 4 * 16;
            let stride = row_bytes.div_ceil(256) * 256;
            let offset = u64::try_from(bytes.len()).expect("bounded upload");
            for row in cube
                .subresource(face, mip)
                .expect("bounded cube index")
                .chunks_exact(row_bytes as usize)
            {
                bytes.extend_from_slice(row);
                bytes.resize(bytes.len() + (stride - row_bytes) as usize, 0);
            }
            copies.push(StagedCopy {
                face,
                mip,
                side,
                stride,
                offset,
            });
        }
    }
    (bytes, copies)
}

fn upload(
    (device, census): (&wgpu::Device, &MemoryCensus),
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    cube: &SceneSpecularCube,
) -> Result<(), PreparationError> {
    let (bytes, copies) = staged_rows(cube);
    let staging = census.create_buffer_init(
        device,
        "authored reflection staging",
        ResourceClass::Staging,
        &wgpu::util::BufferInitDescriptor {
            label: Some("authored reflection upload"),
            contents: &bytes,
            usage: wgpu::BufferUsages::COPY_SRC,
        },
    )?;
    for StagedCopy {
        face,
        mip,
        side,
        stride,
        offset,
    } in copies
    {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: mip,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: face,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
    }
    crate::frame_hold::hold_for_frame(encoder, staging.entry().clone())?;
    Ok(())
}

#[cfg(test)]
mod tests;
