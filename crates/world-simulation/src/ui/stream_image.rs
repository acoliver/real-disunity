use crate::UiError;
use glam::UVec2;
use std::{fmt, num::NonZeroU64, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiStreamImageId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiStreamFrameKey {
    pub id: UiStreamImageId,
    pub revision: NonZeroU64,
}

#[derive(Clone)]
pub struct UiStreamFrame {
    key: UiStreamFrameKey,
    size: UVec2,
    planes: [Arc<Vec<u8>>; 3],
}

impl UiStreamFrame {
    pub fn new(
        key: UiStreamFrameKey,
        size: UVec2,
        planes: [Arc<Vec<u8>>; 3],
    ) -> Result<Self, UiError> {
        let width = usize::try_from(size.x).map_err(|_| UiError::InvalidStreamFrame)?;
        let height = usize::try_from(size.y).map_err(|_| UiError::InvalidStreamFrame)?;
        let chroma_width =
            usize::try_from(size.x.div_ceil(2)).map_err(|_| UiError::InvalidStreamFrame)?;
        let chroma_height =
            usize::try_from(size.y.div_ceil(2)).map_err(|_| UiError::InvalidStreamFrame)?;
        let luma_len = width
            .checked_mul(height)
            .ok_or(UiError::InvalidStreamFrame)?;
        let chroma_len = chroma_width
            .checked_mul(chroma_height)
            .ok_or(UiError::InvalidStreamFrame)?;
        if size.min_element() == 0
            || planes[0].len() != luma_len
            || planes[1].len() != chroma_len
            || planes[2].len() != chroma_len
        {
            return Err(UiError::InvalidStreamFrame);
        }
        Ok(Self { key, size, planes })
    }

    pub fn key(&self) -> UiStreamFrameKey {
        self.key
    }

    pub fn size(&self) -> UVec2 {
        self.size
    }

    pub fn planes(&self) -> &[Arc<Vec<u8>>; 3] {
        &self.planes
    }
}

impl fmt::Debug for UiStreamFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UiStreamFrame")
            .field("key", &self.key)
            .field("size", &self.size)
            .field(
                "plane_lengths",
                &self.planes.each_ref().map(|plane| plane.len()),
            )
            .finish()
    }
}

impl PartialEq for UiStreamFrame {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.size == other.size
            && self
                .planes
                .iter()
                .zip(&other.planes)
                .all(|(left, right)| Arc::ptr_eq(left, right))
    }
}

impl Eq for UiStreamFrame {}
