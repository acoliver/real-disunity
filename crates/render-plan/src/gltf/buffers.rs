use super::{GltfError, limits, sparse};

pub(super) fn validate(
    document: &gltf::Document,
    blob: &[u8],
    max_sparse_entries: usize,
) -> Result<(), GltfError> {
    for buffer in document.buffers() {
        if let gltf::buffer::Source::Uri(_) = buffer.source() {
            return Err(GltfError::unsupported("URI buffers"));
        }
        if buffer.length() > blob.len() || blob.len() - buffer.length() > 3 {
            return Err(GltfError::invalid(
                "BIN chunk does not match its buffer declaration",
            ));
        }
    }
    for view in document.views() {
        if view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > view.buffer().length())
        {
            return Err(GltfError::invalid("buffer view exceeds its buffer"));
        }
    }
    // Multiple accessors can reuse the same index bytes. Bound the work across scans.
    let mut entries = limits::Budget::new("sparse entries", max_sparse_entries);
    for accessor in document.accessors() {
        validate_accessor(&accessor, blob, &mut entries)?;
    }
    Ok(())
}

fn validate_accessor(
    accessor: &gltf::Accessor<'_>,
    blob: &[u8],
    entries: &mut limits::Budget,
) -> Result<(), GltfError> {
    use gltf::accessor::Dimensions;
    let component = accessor.data_type().size();
    let matrix_order: usize = match accessor.dimensions() {
        Dimensions::Mat2 => 2,
        Dimensions::Mat3 => 3,
        Dimensions::Mat4 => 4,
        _ => 0,
    };
    let element_size = if matrix_order == 0 {
        accessor.size()
    } else {
        matrix_order * (matrix_order * component).next_multiple_of(4)
    };
    let alignment = if matrix_order == 0 { component } else { 4 };
    if let Some(view) = accessor.view() {
        validate_base(accessor, &view, element_size, alignment)?;
    } else if accessor.sparse().is_none() {
        return Err(GltfError::unsupported("accessor without a buffer view"));
    }
    sparse::validate(accessor, blob, element_size, alignment, entries)
}

fn validate_base(
    accessor: &gltf::Accessor<'_>,
    view: &gltf::buffer::View<'_>,
    element_size: usize,
    alignment: usize,
) -> Result<(), GltfError> {
    let component = accessor.data_type().size();
    let absolute_offset = view.offset().checked_add(accessor.offset());
    if !accessor.offset().is_multiple_of(component)
        || absolute_offset.is_none_or(|offset| !offset.is_multiple_of(alignment))
    {
        return Err(GltfError::invalid("invalid accessor alignment"));
    }
    let stride = view.stride().unwrap_or(element_size);
    if stride < element_size || !stride.is_multiple_of(alignment) {
        return Err(GltfError::invalid("invalid accessor stride"));
    }
    let end = accessor
        .count()
        .checked_sub(1)
        .and_then(|n| n.checked_mul(stride))
        .and_then(|n| n.checked_add(accessor.offset()))
        .and_then(|n| n.checked_add(element_size));
    if end.is_none_or(|end| end > view.length()) {
        return Err(GltfError::invalid(
            "accessor exceeds its buffer view or is empty",
        ));
    }
    Ok(())
}
