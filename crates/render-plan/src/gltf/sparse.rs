use super::{GltfError, limits::Budget};

pub(super) fn validate(
    accessor: &gltf::Accessor<'_>,
    blob: &[u8],
    element_size: usize,
    alignment: usize,
    entries: &mut Budget,
) -> Result<(), GltfError> {
    let Some(sparse) = accessor.sparse() else {
        return Ok(());
    };
    let count = sparse.count();
    if count == 0 || count > accessor.count() {
        return Err(GltfError::invalid("invalid sparse replacement count"));
    }
    entries.charge(count)?;

    let indices = sparse.indices();
    let width = indices.index_type().size();
    if !indices.offset().is_multiple_of(width) {
        return Err(GltfError::invalid("misaligned sparse indices offset"));
    }
    let slots = packed(blob, &indices.view(), indices.offset(), count, width, width)?;
    let values = sparse.values();
    if !values.offset().is_multiple_of(accessor.data_type().size()) {
        return Err(GltfError::invalid("misaligned sparse values offset"));
    }
    packed(
        blob,
        &values.view(),
        values.offset(),
        count,
        element_size,
        alignment,
    )?;
    validate_slots(slots, width, accessor.count())
}

fn packed<'a>(
    blob: &'a [u8],
    view: &gltf::buffer::View<'_>,
    offset: usize,
    count: usize,
    width: usize,
    alignment: usize,
) -> Result<&'a [u8], GltfError> {
    if view.stride().is_some() || view.target().is_some() {
        return Err(GltfError::invalid("sparse view has a stride or target"));
    }
    let bounds = || GltfError::invalid("sparse data exceeds its buffer view");
    let start = view.offset().checked_add(offset).ok_or_else(bounds)?;
    if !start.is_multiple_of(alignment) {
        return Err(GltfError::invalid("misaligned sparse data"));
    }
    let size = count.checked_mul(width).ok_or_else(bounds)?;
    let end = offset.checked_add(size).ok_or_else(bounds)?;
    if end > view.length() {
        return Err(bounds());
    }
    blob.get(start..start.checked_add(size).ok_or_else(bounds)?)
        .ok_or_else(bounds)
}

fn validate_slots(bytes: &[u8], width: usize, count: usize) -> Result<(), GltfError> {
    let mut previous = None;
    for encoded in bytes.chunks_exact(width) {
        let slot = match *encoded {
            [a] => usize::from(a),
            [a, b] => usize::from(u16::from_le_bytes([a, b])),
            [a, b, c, d] => u32::from_le_bytes([a, b, c, d]) as usize,
            _ => return Err(GltfError::invalid("invalid sparse index width")),
        };
        if slot >= count || previous.is_some_and(|last| slot <= last) {
            return Err(GltfError::invalid(
                "sparse indices must increase within the accessor",
            ));
        }
        previous = Some(slot);
    }
    Ok(())
}
