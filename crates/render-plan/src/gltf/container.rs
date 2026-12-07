use std::{fs::File, io::Read, path::Path};

use super::{GltfAsset, GltfError, GltfLimits, GltfOptions, limits, load_glb};

const HEADER_SIZE: usize = 12;
const CHUNK_HEADER_SIZE: usize = 8;
const JSON: [u8; 4] = *b"JSON";
const BIN: [u8; 4] = *b"BIN\0";

pub(super) fn parse(bytes: &[u8]) -> Result<(&[u8], &[u8]), GltfError> {
    let Some((header, mut chunks)) = bytes.split_first_chunk::<HEADER_SIZE>() else {
        return Err(GltfError::invalid("truncated GLB header"));
    };
    if header[..4] != *b"glTF" {
        return Err(GltfError::invalid("invalid GLB magic"));
    }
    if word(&header[4..8]) != 2 {
        return Err(GltfError::unsupported("GLB version other than 2"));
    }
    if word(&header[8..12]) as usize != bytes.len() {
        return Err(GltfError::invalid(
            "declared GLB length does not match input",
        ));
    }

    let (kind, json) = chunk(&mut chunks)?;
    if kind != JSON {
        return Err(GltfError::invalid("first GLB chunk is not JSON"));
    }
    let mut blob: &[u8] = &[];
    if !chunks.is_empty() {
        let (kind, data) = chunk(&mut chunks)?;
        match kind {
            BIN => blob = data,
            JSON => return Err(GltfError::invalid("duplicate GLB JSON chunk")),
            _ => {}
        }
    }
    while !chunks.is_empty() {
        if matches!(chunk(&mut chunks)?.0, JSON | BIN) {
            return Err(GltfError::invalid("unexpected GLB JSON or BIN chunk"));
        }
    }
    Ok((json, blob))
}

fn chunk<'a>(chunks: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8]), GltfError> {
    let Some((header, rest)) = chunks.split_first_chunk::<CHUNK_HEADER_SIZE>() else {
        return Err(GltfError::invalid("truncated GLB chunk header"));
    };
    let length = word(&header[..4]) as usize;
    if !length.is_multiple_of(4) || length > rest.len() {
        return Err(GltfError::invalid("invalid GLB chunk length"));
    }
    let (data, next) = rest.split_at(length);
    *chunks = next;
    Ok((header[4..].try_into().expect("four-byte chunk type"), data))
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four-byte GLB field"))
}

pub(super) fn check_input_size(length: u64, limits: GltfLimits) -> Result<(), GltfError> {
    if length > limits.max_input_bytes as u64 {
        return Err(GltfError::Limit {
            resource: limits::INPUT_BYTES,
            limit: limits.max_input_bytes,
        });
    }
    Ok(())
}

pub fn load_glb_path(path: impl AsRef<Path>, options: GltfOptions) -> Result<GltfAsset, GltfError> {
    limits::check_json_ceilings(options.limits)?;
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    check_input_size(length, options.limits)?;
    let budget = limits::Budget::new(limits::INPUT_BYTES, options.limits.max_input_bytes);
    let mut bytes = budget.capacity(usize::try_from(length).map_err(|_| budget.error())?)?;
    let mut chunk = [0; 8192];
    loop {
        let read = match file.read(&mut chunk) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        let total = bytes
            .len()
            .checked_add(read)
            .ok_or_else(|| budget.error())?;
        check_input_size(total as u64, options.limits)?;
        budget.reserve(&mut bytes, read)?;
        bytes.extend_from_slice(
            chunk
                .get(..read)
                .expect("File::read returns at most the length of its buffer"),
        );
    }
    load_glb(&bytes, options)
}

fn select_uv<'a, T: AsRef<[[f32; 2]]>>(
    set: u32,
    uv0: Option<&'a T>,
    uv1: Option<&'a T>,
    extra_uvs: &'a BTreeMap<u32, T>,
) -> Option<&'a [[f32; 2]]> {
    match set {
        0 => uv0,
        1 => uv1,
        n => extra_uvs.get(&n),
    }
    .map(AsRef::as_ref)
}
