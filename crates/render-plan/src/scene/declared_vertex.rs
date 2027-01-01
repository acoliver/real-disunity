use super::SceneValidationError;

/// Dense index of a declared vertex format in a scene geometry table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeclaredFormatId(u16);

impl DeclaredFormatId {
    /// Adopts one raw table index.
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw table index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// Vertex bytes paired with their scene-declared format.
#[derive(Clone, Debug)]
pub struct DeclaredVertices {
    pub format: DeclaredFormatId,
    pub bytes: Box<[u8]>,
    pub unpack: Option<[f32; 4]>,
}

impl PartialEq for DeclaredVertices {
    fn eq(&self, other: &Self) -> bool {
        self.format == other.format
            && self.bytes == other.bytes
            && self.unpack.map(|values| values.map(f32::to_bits))
                == other.unpack.map(|values| values.map(f32::to_bits))
    }
}

impl Eq for DeclaredVertices {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeFormat {
    Sint16x2,
    Sint16x4,
    Unorm8x2,
    Unorm8x4,
    Snorm8x4,
    Uint8x4,
    Float32,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32,
    Uint32x2,
}

impl AttributeFormat {
    pub const fn byte_size(self) -> u32 {
        match self {
            Self::Sint16x2
            | Self::Unorm8x4
            | Self::Snorm8x4
            | Self::Uint8x4
            | Self::Float32
            | Self::Uint32 => 4,
            Self::Unorm8x2 => 2,
            Self::Sint16x4 | Self::Float32x2 | Self::Uint32x2 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 => 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeclaredAttribute {
    pub location: u32,
    pub offset: u32,
    pub format: AttributeFormat,
}

/// One declared vertex layout. Each format is exclusively rigid or skinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredVertexFormat {
    pub name: String,
    /// Bytes per vertex, a positive multiple of four.
    pub stride: u32,
    /// Selects the skinned vertex stream and skinning shader contract.
    pub skinned: bool,
    pub attributes: Vec<DeclaredAttribute>,
}

impl DeclaredVertexFormat {
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        if self.stride == 0 || !self.stride.is_multiple_of(4) {
            return Err(SceneValidationError::DeclaredVertexStride);
        }
        for (index, attribute) in self.attributes.iter().enumerate() {
            if attribute
                .offset
                .checked_add(attribute.format.byte_size())
                .is_none_or(|end| end > self.stride)
            {
                return Err(SceneValidationError::DeclaredAttributeOutsideStride { index });
            }
            if self.attributes[..index]
                .iter()
                .any(|other| other.location == attribute.location)
            {
                return Err(SceneValidationError::DuplicateDeclaredAttributeLocation {
                    location: attribute.location,
                });
            }
        }
        Ok(())
    }

    pub fn validate_level(
        &self,
        bytes: &[u8],
        indices: &[u32],
    ) -> Result<(), SceneValidationError> {
        self.validate()?;
        if !bytes.len().is_multiple_of(self.stride as usize) {
            return Err(SceneValidationError::DeclaredVertexByteLength {
                part: "mesh lod",
                observed: bytes.len(),
                stride: self.stride,
            });
        }
        let count = bytes.len() / self.stride as usize;
        for &index in indices {
            if index as usize >= count {
                return Err(SceneValidationError::IndexOutOfRange {
                    part: "mesh lod",
                    index: u64::from(index),
                    limit: count as u64,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attribute(location: u32, offset: u32) -> DeclaredAttribute {
        DeclaredAttribute {
            location,
            offset,
            format: AttributeFormat::Float32x3,
        }
    }

    #[test]
    fn packed_two_channel_colour_uses_two_bytes() {
        assert_eq!(AttributeFormat::Unorm8x2.byte_size(), 2);
        let format = DeclaredVertexFormat {
            name: "position-rg".into(),
            stride: 24,
            skinned: false,
            attributes: vec![
                DeclaredAttribute {
                    location: 0,
                    offset: 0,
                    format: AttributeFormat::Float32x3,
                },
                DeclaredAttribute {
                    location: 2,
                    offset: 20,
                    format: AttributeFormat::Unorm8x2,
                },
            ],
        };
        assert!(format.validate().is_ok());
    }

    #[test]
    fn declared_formats_validate_attribute_extent_and_unique_locations() {
        let valid = DeclaredVertexFormat {
            name: "position".into(),
            skinned: false,
            stride: 12,
            attributes: vec![attribute(0, 0)],
        };
        assert_eq!(valid.attributes[0].format.byte_size(), 12);
        assert!(valid.validate().is_ok());
        let outside = DeclaredVertexFormat {
            stride: 12,
            attributes: vec![attribute(0, 4)],
            ..valid.clone()
        };
        assert!(matches!(
            outside.validate(),
            Err(SceneValidationError::DeclaredAttributeOutsideStride { index: 0 })
        ));
        let duplicate = DeclaredVertexFormat {
            attributes: vec![attribute(0, 0), attribute(0, 0)],
            ..valid
        };
        assert!(matches!(
            duplicate.validate(),
            Err(SceneValidationError::DuplicateDeclaredAttributeLocation { location: 0 })
        ));
    }

    #[test]
    fn declared_strides_are_positive_multiples_of_four() {
        for (stride, valid) in [(0, false), (12, true), (14, false), (15, false), (16, true)] {
            let format = DeclaredVertexFormat {
                name: "position".into(),
                skinned: false,
                stride,
                attributes: vec![attribute(0, 0)],
            };
            let result = format.validate();
            if valid {
                assert!(result.is_ok(), "stride {stride}: {result:?}");
            } else {
                assert!(
                    matches!(result, Err(SceneValidationError::DeclaredVertexStride)),
                    "stride {stride}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn declared_level_bytes_and_indices_fit_the_declared_vertex_table() {
        let format = DeclaredVertexFormat {
            name: "position".into(),
            skinned: false,
            stride: 12,
            attributes: vec![attribute(0, 0)],
        };
        assert!(format.validate_level(&[0; 24], &[0, 1]).is_ok());
        assert!(matches!(
            format.validate_level(&[0; 13], &[0]),
            Err(SceneValidationError::DeclaredVertexByteLength { stride: 12, .. })
        ));
        assert!(matches!(
            format.validate_level(&[0; 12], &[1]),
            Err(SceneValidationError::IndexOutOfRange { limit: 1, .. })
        ));
    }
}
