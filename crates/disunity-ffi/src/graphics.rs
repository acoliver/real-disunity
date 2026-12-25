//! Shaders, materials and render textures of a world, and the world materials of a mesh
//! renderer's slots. The rules live in world-simulation; this file validates strings and records
//! and forwards.
use crate::{
    DisunityResult,
    callbacks::mutate,
    errors::AbiError,
    mesh_renderer::{renderer, set_renderer},
};
use worldrunner_world_simulation::{
    MAX_RENDERER_MATERIALS,
    graphics::{
        ComputeBufferId, MaterialEdit, MaterialId, RenderTextureId, ShaderId, ShaderSource,
        WorldRenderTexture, WorldSampler, WorldShader,
    },
};

/// Longest string accepted, in bytes. The world's own limits are tighter; this bounds what is read.
const MAX_TEXT_BYTES: u32 = 4096;

/// Reads a name or file name the caller passes as UTF-8 bytes.
///
/// # Safety
/// `bytes` spans `length` readable bytes when it is not null.
pub(crate) unsafe fn text(bytes: *const u8, length: u32) -> Result<String, AbiError> {
    if bytes.is_null() || length == 0 || length > MAX_TEXT_BYTES {
        return Err("a name is 1 to 4096 bytes of UTF-8".into());
    }
    // SAFETY: The caller guarantees `length` readable bytes at `bytes`; the checks above reject null and bound the slice length.
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, length as usize) })
        .map(str::to_owned)
        .map_err(|_| "a name must be UTF-8".into())
}

/// Registers a shader by name and writes its id. A shader starts without a source.
///
/// # Safety
/// `name` spans `length` readable bytes; `output` is writable for one id.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_shader_create(
    world: u64,
    name: *const u8,
    length: u32,
    output: *mut u64,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        // SAFETY: The caller guarantees `length` readable bytes at `name`; `text` checks null and bounds the length.
        let name = unsafe { text(name, length) }?;
        let id = s.native.create_shader(WorldShader { name, source: None })?;
        // SAFETY: The null check and caller contract guarantee `output` is writable for one u64.
        unsafe { *output = id.to_bits() };
        Ok(())
    })
}

/// Sets where a shader's programs are: the serialized file the shader object lives in and its
/// path id there. A zero `length` removes the source.
///
/// # Safety
/// `file` spans `length` readable bytes when `length` is not zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_shader_source_write(
    world: u64,
    shader: u64,
    file: *const u8,
    length: u32,
    path_id: i64,
) -> DisunityResult {
    mutate(world, |s| {
        let id = ShaderId::from_bits(shader);
        let current = s.native.shader(id)?.clone();
        let source = if length == 0 {
            None
        } else {
            // SAFETY: The caller guarantees `length` readable bytes at `file`; `text` checks null and bounds the length.
            let file = unsafe { text(file, length) }?;
            Some(ShaderSource { file, path_id })
        };
        s.native
            .update_shader(id, WorldShader { source, ..current })?;
        Ok(())
    })
}

/// What a shader holds. `has_source` is 1 when the shader has a source, whose file is
/// `file_length` bytes of the text after the name and whose object is `path_id` there. On input
/// `text_capacity` is the capacity of the text a caller passes; on output it is the length of the
/// name and the file together.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityShaderInfo {
    pub path_id: i64,
    pub name_length: u32,
    pub file_length: u32,
    pub has_source: u32,
    pub text_capacity: u32,
}

/// Reads a shader. With null `text` only `info` is filled in, to size the text; otherwise the
/// capacity in `info` must hold the name and then the file, which are written to `text`.
///
/// # Safety
/// `info` is readable and writable for one record; `text` is writable for the capacity `info`
/// states, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_shader_read(
    world: u64,
    shader: u64,
    info: *mut DisunityShaderInfo,
    text: *mut u8,
) -> DisunityResult {
    if info.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: The null check and caller contract guarantee `info` is readable for one record.
    let capacity = unsafe { *info }.text_capacity;
    mutate(world, |s| {
        let held = s.native.shader(ShaderId::from_bits(shader))?;
        let file = held
            .source
            .as_ref()
            .map_or("", |source| source.file.as_str());
        let length =
            |text: &str| u32::try_from(text.len()).map_err(|_| AbiError::from("text overflow"));
        let reported = DisunityShaderInfo {
            path_id: held.source.as_ref().map_or(0, |source| source.path_id),
            name_length: length(&held.name)?,
            file_length: length(file)?,
            has_source: u32::from(held.source.is_some()),
            text_capacity: length(&format!("{}{file}", held.name))?,
        };
        if !text.is_null() {
            if capacity < reported.text_capacity {
                return Err("the text capacity is too small".into());
            }
            // SAFETY: The caller provides `text` writable for `capacity` bytes. The capacity check above
            // covers both copies and their destination offset; both source strings remain alive here.
            unsafe {
                std::ptr::copy_nonoverlapping(held.name.as_ptr(), text, held.name.len());
                std::ptr::copy_nonoverlapping(file.as_ptr(), text.add(held.name.len()), file.len());
            }
        }
        // SAFETY: The null check and caller contract guarantee `info` is writable for one record.
        unsafe { *info = reported };
        Ok(())
    })
}

/// Removes a shader. Materials that name it keep the stale id.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_shader_destroy(world: u64, shader: u64) -> DisunityResult {
    mutate(world, |s| {
        s.native.destroy_shader(ShaderId::from_bits(shader))?;
        Ok(())
    })
}

/// Creates a material of a live shader and writes its id.
///
/// # Safety
/// `output` is writable for one id.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_material_create(
    world: u64,
    shader: u64,
    output: *mut u64,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let id = s.native.create_material(ShaderId::from_bits(shader))?;
        // SAFETY: The null check and caller contract guarantee `output` is writable for one u64.
        unsafe { *output = id.to_bits() };
        Ok(())
    })
}

/// Removes a material. Renderer slots that name it read as having none.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_material_destroy(world: u64, material: u64) -> DisunityResult {
    mutate(world, |s| {
        s.native.destroy_material(MaterialId::from_bits(material))?;
        Ok(())
    })
}

fn edit(world: u64, material: u64, edit: MaterialEdit) -> DisunityResult {
    mutate(world, |s| {
        s.native
            .edit_material(MaterialId::from_bits(material), edit)?;
        Ok(())
    })
}

/// Points a material at another live shader.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_material_shader_write(
    world: u64,
    material: u64,
    shader: u64,
) -> DisunityResult {
    edit(
        world,
        material,
        MaterialEdit::Shader(ShaderId::from_bits(shader)),
    )
}

/// Sets the queue a material renders in; -1 leaves the choice to the shader.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_material_render_queue_write(
    world: u64,
    material: u64,
    queue: i32,
) -> DisunityResult {
    edit(world, material, MaterialEdit::RenderQueue(queue))
}

/// Switches a pass, named by its `LightMode`, on (`enabled` 1) or off (0).
///
/// # Safety
/// `name` spans `length` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_material_pass_write(
    world: u64,
    material: u64,
    name: *const u8,
    length: u32,
    enabled: u32,
) -> DisunityResult {
    mutate(world, |s| {
        if enabled > 1 {
            return Err("a pass is enabled with 0 or 1".into());
        }
        // SAFETY: The caller guarantees `length` readable bytes at `name`; `text` checks null and bounds the length.
        let name = unsafe { text(name, length) }?;
        let change = MaterialEdit::Pass {
            name,
            enabled: enabled == 1,
        };
        s.native
            .edit_material(MaterialId::from_bits(material), change)?;
        Ok(())
    })
}

/// Makes `pass` of a material the active pass for the immediate-mode draws that follow. The
/// caller checks the pass against the shader's pass count; the world holds none.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_material_set_pass(
    world: u64,
    material: u64,
    pass: u32,
) -> DisunityResult {
    mutate(world, |s| {
        s.native
            .set_active_pass(MaterialId::from_bits(material), pass)?;
        Ok(())
    })
}

/// Binds the compute buffer `buffer` to the property `name` of a material as a structured
/// buffer, replacing the buffer bound to the name. A `buffer` of 0 removes the binding. A buffer
/// that is not alive is refused and the material is unchanged. Draws of the material read the
/// buffer's contents when the host draws.
///
/// # Safety
/// `name` spans `length` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_material_set_buffer(
    world: u64,
    material: u64,
    name: *const u8,
    length: u32,
    buffer: u64,
) -> DisunityResult {
    mutate(world, |s| {
        // SAFETY: The caller guarantees `length` readable bytes at `name`; `text` checks null and bounds the length.
        let name = unsafe { text(name, length) }?;
        let buffer = (buffer != 0).then(|| ComputeBufferId::from_bits(buffer));
        s.native
            .set_material_buffer(MaterialId::from_bits(material), name, buffer)?;
        Ok(())
    })
}

/// The active pass: `active` is 1 when a pass is active, and then `material` and `pass` name it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityActivePass {
    pub material: u64,
    pub pass: u32,
    pub active: u32,
}

/// # Safety
/// `output` is writable for one record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_active_pass_read(
    world: u64,
    output: *mut DisunityActivePass,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let held = s
            .native
            .active_pass()
            .map_or_else(DisunityActivePass::default, |pass| DisunityActivePass {
                material: pass.material.to_bits(),
                pass: pass.pass,
                active: 1,
            });
        // SAFETY: The null check and caller contract guarantee `output` is writable for one record.
        unsafe { *output = held };
        Ok(())
    })
}

/// What a material holds besides its properties. `generation` rises with every edit.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMaterialInfo {
    pub shader: u64,
    pub render_queue: i32,
    pub keyword_count: u32,
    pub disabled_pass_count: u32,
    pub generation: u64,
}

/// # Safety
/// `output` is writable for one record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_material_read(
    world: u64,
    material: u64,
    output: *mut DisunityMaterialInfo,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let held = s.native.material(MaterialId::from_bits(material))?;
        let count = |len: usize| u32::try_from(len).map_err(|_| AbiError::from("count overflow"));
        // SAFETY: The null check and caller contract guarantee `output` is writable for one record.
        unsafe {
            *output = DisunityMaterialInfo {
                shader: held.shader.to_bits(),
                render_queue: held.render_queue,
                keyword_count: count(held.keywords.len())?,
                disabled_pass_count: count(held.disabled_passes.len())?,
                generation: held.generation,
            };
        }
        Ok(())
    })
}

/// A render texture's description; booleans are 0 or 1. `format` is the engine's
/// `GraphicsFormat` value. `dimension` is its `TextureDimension` (2D, 3D, cube, 2D array or cube
/// array) and `volume_depth` its slices, layers or cube-array faces (1 for 2D and cube).
/// `auto_generate_mips` is 1 when the host regenerates the smaller mip levels whenever the texture
/// is drawn into and 0 when only a generate-mips record fills them. `wrap_*`, `filter`,
/// `aniso_level` and `mip_bias` are the sampler, with the values of `DisunitySampler`.
/// `depth_stencil_format` is the requested depth/stencil GraphicsFormat, or zero for depth bits.
/// `generation` is ignored on input and starts at 1.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityRenderTexture {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub depth_bits: u32,
    pub mip_count: u32,
    pub srgb: u32,
    pub dimension: u32,
    pub volume_depth: u32,
    pub auto_generate_mips: u32,
    pub wrap_u: u32,
    pub wrap_v: u32,
    pub wrap_w: u32,
    pub filter: u32,
    pub aniso_level: u32,
    pub mip_bias: f32,
    pub depth_stencil_format: u32,
    pub generation: u64,
}

impl DisunityRenderTexture {
    pub(crate) fn to_native(self) -> Result<WorldRenderTexture, AbiError> {
        if self.srgb > 1 {
            return Err("a render texture's sRGB flag is 0 or 1".into());
        }
        if self.auto_generate_mips > 1 {
            return Err("a render texture's auto-generate-mips flag is 0 or 1".into());
        }
        Ok(WorldRenderTexture {
            width: self.width,
            height: self.height,
            format: self.format,
            depth_bits: self.depth_bits,
            depth_stencil_format: self.depth_stencil_format,
            mip_count: self.mip_count,
            srgb: self.srgb == 1,
            dimension: self.dimension,
            volume_depth: self.volume_depth,
            auto_generate_mips: self.auto_generate_mips == 1,
            sampler: WorldSampler {
                wrap_u: self.wrap_u,
                wrap_v: self.wrap_v,
                wrap_w: self.wrap_w,
                filter: self.filter,
                aniso_level: self.aniso_level,
                mip_bias: self.mip_bias,
            },
            generation: 0,
        })
    }
}

/// Creates a render texture and writes its id.
///
/// # Safety
/// `desc` is readable for one record; `output` is writable for one id.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_create(
    world: u64,
    desc: *const DisunityRenderTexture,
    output: *mut u64,
) -> DisunityResult {
    if desc.is_null() || output.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: The null check and caller contract guarantee `desc` is readable for one record.
    let desc = unsafe { *desc };
    mutate(world, |s| {
        let id = s.native.create_render_texture(desc.to_native()?)?;
        // SAFETY: The null check and caller contract guarantee `output` is writable for one u64.
        unsafe { *output = id.to_bits() };
        Ok(())
    })
}

/// Replaces a render texture's description and raises its generation.
///
/// # Safety
/// `desc` is readable for one record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_write(
    world: u64,
    texture: u64,
    desc: *const DisunityRenderTexture,
) -> DisunityResult {
    if desc.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: The null check and caller contract guarantee `desc` is readable for one record.
    let desc = unsafe { *desc };
    mutate(world, |s| {
        s.native
            .update_render_texture(RenderTextureId::from_bits(texture), desc.to_native()?)?;
        Ok(())
    })
}

/// # Safety
/// `output` is writable for one record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_read(
    world: u64,
    texture: u64,
    output: *mut DisunityRenderTexture,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let held = s
            .native
            .render_texture(RenderTextureId::from_bits(texture))?;
        // SAFETY: The null check and caller contract guarantee `output` is writable for one record.
        unsafe {
            *output = DisunityRenderTexture {
                width: held.width,
                height: held.height,
                format: held.format,
                depth_bits: held.depth_bits,
                depth_stencil_format: held.depth_stencil_format,
                mip_count: held.mip_count,
                srgb: u32::from(held.srgb),
                dimension: held.dimension,
                volume_depth: held.volume_depth,
                auto_generate_mips: u32::from(held.auto_generate_mips),
                wrap_u: held.sampler.wrap_u,
                wrap_v: held.sampler.wrap_v,
                wrap_w: held.sampler.wrap_w,
                filter: held.sampler.filter,
                aniso_level: held.sampler.aniso_level,
                mip_bias: held.sampler.mip_bias,
                generation: held.generation,
            };
        }
        Ok(())
    })
}

/// Removes a render texture. Whatever names it goes stale.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_render_texture_destroy(world: u64, texture: u64) -> DisunityResult {
    mutate(world, |s| {
        s.native
            .destroy_render_texture(RenderTextureId::from_bits(texture))?;
        Ok(())
    })
}

/// Sets the world material of each slot of a renderer; an id of 0 leaves a slot without one.
/// `count` is at most the renderer's `material_count`, and slots past it have none. Every
/// nonzero id must name a live material. A rejected call changes nothing.
///
/// # Safety
/// `materials` is readable for `count` ids, or null when `count` is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_mesh_renderer_materials_write(
    world: u64,
    handle: u64,
    materials: *const u64,
    count: u32,
) -> DisunityResult {
    if count > MAX_RENDERER_MATERIALS || (count > 0 && materials.is_null()) {
        return DisunityResult::invalid_argument();
    }
    let given: &[u64] = if count == 0 {
        &[]
    } else {
        // SAFETY: The caller provides `count` readable ids; checks above reject null for nonzero count and cap the length.
        unsafe { std::slice::from_raw_parts(materials, count as usize) }
    };
    mutate(world, |s| {
        let (id, mut current) = renderer(s, handle)?;
        let mut slots = Vec::with_capacity(given.len());
        for &bits in given {
            slots.push(if bits == 0 {
                None
            } else {
                let material = MaterialId::from_bits(bits);
                s.native.material(material)?;
                Some(material)
            });
        }
        current.slot_materials = slots;
        set_renderer(s, id, current)
    })
}

/// Reads the world material ids of a renderer's slots into `materials` (up to `capacity` ids,
/// 0 for a slot without one) and writes how many slots are set to `count`.
///
/// # Safety
/// `materials` is writable for `capacity` ids, or null when `capacity` is zero; `count` is
/// writable for one value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_mesh_renderer_materials_read(
    world: u64,
    handle: u64,
    materials: *mut u64,
    capacity: u32,
    count: *mut u32,
) -> DisunityResult {
    if count.is_null() || (capacity > 0 && materials.is_null()) {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let (_, current) = renderer(s, handle)?;
        let held =
            u32::try_from(current.slot_materials.len()).map_err(|_| "slot count overflow")?;
        // SAFETY: The null check and caller contract guarantee `count` is writable for one u32.
        unsafe { *count = held };
        if capacity == 0 {
            return Ok(());
        }
        if capacity < held {
            return Err("renderer material capacity is too small".into());
        }
        for (index, slot) in current.slot_materials.iter().enumerate() {
            let bits = slot.map_or(0, MaterialId::to_bits);
            // SAFETY: The caller provides `capacity` writable ids and the capacity check covers every slot.
            unsafe { materials.add(index).write(bits) };
        }
        Ok(())
    })
}
