use super::GltfError;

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
