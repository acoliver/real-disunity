//! Object writer for the player Shader layout read by the parent module.

use std::collections::BTreeMap;

use super::{CompiledBlobs, ParsedShader, Pass, Shader, ShaderProperty, StagePrograms, SubShader};
use crate::{
    SerializedError,
    shader_program::{
        Binding, ConstantBuffer, PlayerSubProgram, Program, ProgramParameters, ValueParam,
    },
    shader_records::{ProgramEntry, platform_program_types, program_table},
    shader_state::{BLEND_TARGETS, FIXED, ShaderState, StateValue},
    write::{ObjectWriter, WriteError},
};

type WriteResult<T> = Result<T, SerializedError>;

impl Shader {
    /// Encodes the player Shader layout into bytes for [`crate::write::ObjectData::data`].
    /// Supply decompressed chunks in `self.compiled.platforms` order, with a program table at
    /// the start of each populated platform's first chunk. The writer keeps platform IDs and
    /// stage counts and rebuilds `offsets`, `compressed_lengths`, `decompressed_lengths` and
    /// `blob` from these chunks. `big_endian` controls object fields only; chunk bytes are
    /// preserved verbatim across compression and decompression.
    ///
    /// # Errors
    /// Rejects counts or sizes that do not fit, inconsistent platform or chunk tables,
    /// missing or empty variant entries, unpaired player variants and parameter indices, inline
    /// sub-programs, and render state shapes the reader cannot represent. Variant types must
    /// map to a supplied platform via [`platform_program_types`]. Record contents, including
    /// executable code, are the caller's responsibility.
    pub fn write_object(
        &self,
        platform_chunks: &[Vec<Vec<u8>>],
        big_endian: bool,
    ) -> Result<Vec<u8>, SerializedError> {
        let tables = entry_tables(&self.compiled, platform_chunks)?;
        for sub_shader in &self.parsed.sub_shaders {
            for pass in &sub_shader.passes {
                for program in stage_programs(&pass.programs) {
                    validate_program(program, &tables)?;
                }
            }
        }

        let mut w = ObjectWriter::new(big_endian);
        w.string(&self.name)?;
        write_parsed(&mut w, &self.parsed)?;
        write_compiled(&mut w, &self.compiled, platform_chunks)?;
        w.pptrs(&self.dependencies)?;
        array(&mut w, &self.non_modifiable_textures, |w, (name, ptr)| {
            w.string(name)?.pptr(*ptr);
            Ok(())
        })?;
        w.u8(u8::from(self.is_baked))
            .align()
            .bytes(&self.asset_guid)
            .i64(self.asset_local_identifier);
        let bytes = w.finish();
        u32::try_from(bytes.len()).map_err(|_| WriteError::TooLarge("object size"))?;
        Ok(bytes)
    }
}

fn invalid(reason: &'static str) -> SerializedError {
    SerializedError::InvalidShaderWrite(reason)
}

fn entry_tables(
    compiled: &CompiledBlobs,
    chunks: &[Vec<Vec<u8>>],
) -> WriteResult<BTreeMap<u32, Vec<ProgramEntry>>> {
    if compiled.platforms.len() != chunks.len()
        || compiled.platforms.len() != compiled.stage_counts.len()
    {
        return Err(invalid(
            "platforms, chunk groups and stage counts must have the same length",
        ));
    }
    let mut tables = BTreeMap::new();
    for (&platform, chunks) in compiled.platforms.iter().zip(chunks) {
        let entries = match chunks.first() {
            Some(first) => {
                let lengths: Vec<_> = chunks.iter().map(Vec::len).collect();
                program_table(first, &lengths)?
            }
            None => Vec::new(),
        };
        if tables.insert(platform, entries).is_some() {
            return Err(invalid("compiled platform IDs must be unique"));
        }
    }
    Ok(tables)
}

fn validate_program(
    program: &Program,
    tables: &BTreeMap<u32, Vec<ProgramEntry>>,
) -> WriteResult<()> {
    if !program.sub_programs.is_empty() {
        return Err(invalid("inline sub-programs are unsupported"));
    }
    for (variant, parameters) in program.variant_blobs()? {
        let entries = tables
            .iter()
            .find(|&(&platform, _)| {
                platform_program_types(platform)
                    .is_some_and(|types| types.contains(&variant.gpu_program_type))
            })
            .map(|(_, entries)| entries)
            .ok_or_else(|| invalid("a variant has no matching compiled platform"))?;
        for index in [variant.blob_index, parameters] {
            if usize::try_from(index)
                .ok()
                .and_then(|index| entries.get(index))
                .is_none_or(|entry| entry.range.is_empty())
            {
                return Err(invalid("a variant names a missing or empty blob entry"));
            }
        }
    }
    Ok(())
}

fn array<T>(
    w: &mut ObjectWriter,
    values: &[T],
    mut item: impl FnMut(&mut ObjectWriter, &T) -> WriteResult<()>,
) -> WriteResult<()> {
    w.count(values.len(), "Shader array count")?;
    for value in values {
        item(w, value)?;
    }
    w.align();
    Ok(())
}

fn array_infallible<T>(
    w: &mut ObjectWriter,
    values: &[T],
    mut item: impl FnMut(&mut ObjectWriter, &T),
) -> WriteResult<()> {
    array(w, values, |w, value| {
        item(w, value);
        Ok(())
    })
}

fn strings(w: &mut ObjectWriter, values: &[String]) -> WriteResult<()> {
    array(w, values, |w, value| {
        w.string(value)?;
        Ok(())
    })
}

fn string_pairs(w: &mut ObjectWriter, values: &[(String, String)]) -> WriteResult<()> {
    array(w, values, |w, (key, value)| {
        w.string(key)?.string(value)?;
        Ok(())
    })
}

fn write_parsed(w: &mut ObjectWriter, parsed: &ParsedShader) -> WriteResult<()> {
    array(w, &parsed.properties, write_property)?;
    array(w, &parsed.sub_shaders, write_sub_shader)?;
    strings(w, &parsed.keyword_names)?;
    w.byte_array(&parsed.keyword_flags)?;
    w.string(&parsed.name)?
        .string(&parsed.custom_editor)?
        .string(&parsed.fallback)?;
    string_pairs(w, &parsed.dependencies)?;
    string_pairs(w, &parsed.pipeline_editors)?;
    w.u8(u8::from(parsed.disable_no_sub_shaders_message))
        .align();
    Ok(())
}

fn write_property(w: &mut ObjectWriter, prop: &ShaderProperty) -> WriteResult<()> {
    w.string(&prop.name)?.string(&prop.description)?;
    strings(w, &prop.attributes)?;
    w.i32(prop.kind).u32(prop.flags).floats(&prop.default_value);
    w.string(&prop.default_texture)?.i32(prop.texture_dimension);
    Ok(())
}

fn write_sub_shader(w: &mut ObjectWriter, sub_shader: &SubShader) -> WriteResult<()> {
    array(w, &sub_shader.passes, write_pass)?;
    string_pairs(w, &sub_shader.tags)?;
    w.i32(sub_shader.lod);
    Ok(())
}

fn write_pass(w: &mut ObjectWriter, pass: &Pass) -> WriteResult<()> {
    array(w, &pass.name_indices, |w, (name, index)| {
        w.string(name)?.i32(*index);
        Ok(())
    })?;
    w.i32(pass.kind);
    write_state(w, &pass.state)?;
    w.u32(pass.program_mask);
    for program in stage_programs(&pass.programs) {
        write_program(w, program)?;
    }
    w.u8(u8::from(pass.has_instancing_variant))
        .u8(u8::from(pass.has_procedural_instancing_variant))
        .align()
        .string(&pass.use_name)?
        .string(&pass.name)?
        .string(&pass.texture_name)?;
    string_pairs(w, &pass.tags)
}

fn stage_programs(stages: &StagePrograms) -> [&Program; 6] {
    [
        &stages.vertex,
        &stages.fragment,
        &stages.geometry,
        &stages.hull,
        &stages.domain,
        &stages.ray_tracing,
    ]
}

fn write_state(w: &mut ObjectWriter, state: &ShaderState) -> WriteResult<()> {
    if state.blend.len() != BLEND_TARGETS {
        return Err(invalid("the state must have exactly eight blend targets"));
    }
    w.string(&state.name)?;
    for target in &state.blend {
        state_values(
            w,
            [
                &target.src,
                &target.dst,
                &target.src_alpha,
                &target.dst_alpha,
                &target.op,
                &target.op_alpha,
                &target.color_mask,
            ],
        )?;
    }
    w.u8(u8::from(state.separate_blend)).align();
    let depth = &state.depth;
    state_values(
        w,
        [
            &depth.clip,
            &depth.test,
            &depth.write,
            &depth.cull,
            &depth.conservative,
            &depth.offset_factor,
            &depth.offset_units,
            &depth.alpha_to_mask,
        ],
    )?;
    let stencil = &state.stencil;
    for ops in [&stencil.both, &stencil.front, &stencil.back] {
        state_values(w, [&ops.pass, &ops.fail, &ops.z_fail, &ops.compare])?;
    }
    state_values(
        w,
        [&stencil.read_mask, &stencil.write_mask, &stencil.reference],
    )?;
    let fog = &state.fog;
    state_values(
        w,
        [&fog.start, &fog.end, &fog.density]
            .into_iter()
            .chain(&fog.color),
    )?;
    state_property(w, fog.color_property.as_deref())?;
    w.i32(fog.mode).i32(state.gpu_program_id);
    string_pairs(w, &state.tags)?;
    w.i32(state.lod).u8(u8::from(state.lighting)).align();
    Ok(())
}

fn state_values<'a>(
    w: &mut ObjectWriter,
    values: impl IntoIterator<Item = &'a StateValue>,
) -> WriteResult<()> {
    for value in values {
        w.f32(value.value);
        state_property(w, value.property.as_deref())?;
    }
    Ok(())
}

fn state_property(w: &mut ObjectWriter, property: Option<&str>) -> WriteResult<()> {
    if property == Some(FIXED) {
        return Err(invalid("the fixed-state marker cannot be a property name"));
    }
    w.string(property.unwrap_or(FIXED))?;
    Ok(())
}

fn write_program(w: &mut ObjectWriter, program: &Program) -> WriteResult<()> {
    w.i32(0); // Inline sub-programs were rejected before writing.
    array(w, &program.player_sub_programs, |w, variants| {
        array(w, variants, write_variant)
    })?;
    array(w, &program.parameter_blob_indices, |w, indices| {
        words(w, indices)
    })?;
    write_parameters(w, &program.common_parameters)?;
    keyword_indices(w, &program.keyword_state_mask)
}

fn write_variant(w: &mut ObjectWriter, variant: &PlayerSubProgram) -> WriteResult<()> {
    w.u32(variant.blob_index);
    keyword_indices(w, &variant.keyword_indices)?;
    w.i64(variant.requirements)
        .u8(variant.gpu_program_type.to_ne_bytes()[0])
        .align();
    Ok(())
}

fn keyword_indices(w: &mut ObjectWriter, values: &[u16]) -> WriteResult<()> {
    array(w, values, |w, &value| {
        w.u16(value);
        Ok(())
    })
}

fn words(w: &mut ObjectWriter, values: &[u32]) -> WriteResult<()> {
    array(w, values, |w, &value| {
        w.u32(value);
        Ok(())
    })
}

fn write_parameters(w: &mut ObjectWriter, params: &ProgramParameters) -> WriteResult<()> {
    array_infallible(w, &params.vectors, write_value)?;
    array_infallible(w, &params.matrices, write_value)?;
    array(w, &params.textures, |w, texture| {
        w.i32(texture.name_index)
            .i32(texture.index)
            .i32(texture.sampler_index)
            .u8(u8::from(texture.multisampled))
            .u8(texture.dimension.to_ne_bytes()[0])
            .align();
        Ok(())
    })?;
    array_infallible(w, &params.buffers, write_binding)?;
    array(w, &params.constant_buffers, write_buffer)?;
    array_infallible(w, &params.constant_buffer_bindings, write_binding)?;
    array(w, &params.uavs, |w, param| {
        w.i32(param.name_index)
            .i32(param.index)
            .i32(param.original_index);
        Ok(())
    })?;
    array(w, &params.samplers, |w, param| {
        w.u32(param.sampler).i32(param.bind_point);
        Ok(())
    })
}

fn write_buffer(w: &mut ObjectWriter, buffer: &ConstantBuffer) -> WriteResult<()> {
    w.i32(buffer.name_index);
    array_infallible(w, &buffer.matrices, write_value)?;
    array_infallible(w, &buffer.vectors, write_value)?;
    array(w, &buffer.structs, |w, param| {
        w.i32(param.name_index)
            .i32(param.index)
            .i32(param.array_size)
            .i32(param.struct_size);
        array_infallible(w, &param.vectors, write_value)?;
        array_infallible(w, &param.matrices, write_value)
    })?;
    w.i32(buffer.size).u8(u8::from(buffer.partial)).align();
    Ok(())
}

fn write_binding(w: &mut ObjectWriter, binding: &Binding) {
    w.i32(binding.name_index)
        .i32(binding.index)
        .i32(binding.array_size);
}

fn write_value(w: &mut ObjectWriter, value: &ValueParam) {
    w.i32(value.name_index)
        .i32(value.index)
        .i32(value.array_size)
        .u8(value.kind.to_ne_bytes()[0])
        .u8(value.dimension.to_ne_bytes()[0])
        .align();
}

#[derive(Clone, Copy)]
struct Chunk {
    offset: u32,
    compressed: u32,
    decompressed: u32,
}

fn write_compiled(
    w: &mut ObjectWriter,
    compiled: &CompiledBlobs,
    platform_chunks: &[Vec<Vec<u8>>],
) -> WriteResult<()> {
    type Column = fn(&Chunk) -> u32;

    let mut blob = Vec::new();
    let rows = platform_chunks
        .iter()
        .map(|chunks| {
            chunks
                .iter()
                .map(|chunk| append_chunk(&mut blob, chunk))
                .collect()
        })
        .collect::<WriteResult<Vec<Vec<_>>>>()?;
    words(w, &compiled.platforms)?;
    let columns: [Column; 3] = [|c| c.offset, |c| c.compressed, |c| c.decompressed];
    for column in columns {
        array(w, &rows, |w, row| {
            array(w, row, |w, chunk| {
                w.u32(column(chunk));
                Ok(())
            })
        })?;
    }
    w.byte_array(&blob)?;
    words(w, &compiled.stage_counts)
}

/// Emits a single literal-only LZ4 sequence, including the final length byte at exact
/// extension boundaries. The blob length is signed on disk; check it before reserving.
fn append_chunk(blob: &mut Vec<u8>, bytes: &[u8]) -> WriteResult<Chunk> {
    let too_large = || WriteError::TooLarge("compressed Shader blob");
    let literals = bytes.len();
    let extra = literals.saturating_sub(15);
    let extensions = if literals < 15 { 0 } else { extra / 255 + 1 };
    let compressed = literals.checked_add(1 + extensions).ok_or_else(too_large)?;
    let end = blob
        .len()
        .checked_add(compressed)
        .filter(|&len| i32::try_from(len).is_ok())
        .ok_or_else(too_large)?;
    let chunk = Chunk {
        offset: u32::try_from(blob.len())
            .map_err(|_| WriteError::TooLarge("Shader chunk offset"))?,
        compressed: u32::try_from(compressed)
            .map_err(|_| WriteError::TooLarge("compressed Shader chunk"))?,
        decompressed: u32::try_from(literals)
            .map_err(|_| WriteError::TooLarge("decompressed Shader chunk"))?,
    };
    blob.try_reserve(compressed)
        .map_err(|_| invalid("cannot allocate the compressed blob"))?;
    // `min(15)` keeps the literal count in the high nibble.
    blob.push(u8::try_from(literals.min(15)).map_err(|_| too_large())? << 4);
    if literals >= 15 {
        blob.resize(end - literals - 1, 255);
        blob.push(u8::try_from(extra % 255).map_err(|_| too_large())?);
    }
    blob.extend_from_slice(bytes);
    Ok(chunk)
}
