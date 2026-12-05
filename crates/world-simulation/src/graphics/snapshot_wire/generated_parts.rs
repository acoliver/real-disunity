//! Indexed generated renderer payloads, shared by all renderer sets that name the view.
use std::sync::Arc;

use super::WireError;
use super::codec::{Reader, Wire, Writer};
use crate::ComponentHandle;
use crate::graphics::{
    GeneratedColour, MAX_UI_INDICES, MAX_UI_VERTICES, RendererMesh, UiExtraUv, UiGeometry, UiVertex,
};

impl Wire for RendererMesh {
    fn write(&self, out: &mut Writer) -> Result<(), WireError> {
        match self {
            Self::Asset(id) => {
                0_u8.write(out)?;
                id.write(out)
            }
            Self::Generated {
                component,
                geometry,
                tint,
                colour,
                sort_origin,
            } => {
                let tag = match colour {
                    GeneratedColour::CanvasGamma => 1_u8,
                    GeneratedColour::Linear => 2_u8,
                };
                tag.write(out)?;
                component.write(out)?;
                sort_origin.write(out)?;
                tint.write(out)?;
                geometry.write(out)
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match u8::read(input)? {
            0 => Ok(Self::Asset(u64::read(input)?)),
            tag @ (1 | 2) => Ok(Self::Generated {
                colour: if tag == 1 {
                    GeneratedColour::CanvasGamma
                } else {
                    GeneratedColour::Linear
                },
                component: ComponentHandle::read(input)?,
                sort_origin: <[f32; 3]>::read(input)?,
                tint: <[f32; 4]>::read(input)?,
                geometry: Arc::new(UiGeometry::read(input)?),
            }),
            tag => Err(WireError::UnknownTag(u32::from(tag))),
        }
    }
}

const VERTEX_BYTES: usize = (3 + 3 + 4 + 4 + 4) * size_of::<f32>();

impl Wire for UiGeometry {
    fn write(&self, out: &mut Writer) -> Result<(), WireError> {
        u32::try_from(self.vertices().len())
            .map_err(|_| WireError::TooLong)?
            .write(out)?;
        u32::try_from(self.indices().len())
            .map_err(|_| WireError::TooLong)?
            .write(out)?;
        for v in self.vertices() {
            v.position.write(out)?;
            v.normal.write(out)?;
            v.uv.write(out)?;
            v.extra_uv.uv0_zw.write(out)?;
            v.extra_uv.uv1.write(out)?;
            v.color.write(out)?;
        }
        for index in self.indices() {
            index.write(out)?;
        }
        Ok(())
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        let vertices = u32::read(input)? as usize;
        let indices = u32::read(input)? as usize;
        if vertices > MAX_UI_VERTICES || indices > MAX_UI_INDICES {
            return Err(WireError::TooLong);
        }
        if !indices.is_multiple_of(3) {
            return Err(WireError::InvalidGeneratedGeometry);
        }
        let payload = input.take(vertices * VERTEX_BYTES + indices * size_of::<u32>())?;
        let mut input = Reader::new(payload);
        let vertices = (0..vertices)
            .map(|_| read_vertex(&mut input))
            .collect::<Result<_, _>>()?;
        let indices = (0..indices)
            .map(|_| u32::read(&mut input))
            .collect::<Result<_, _>>()?;
        Self::new(vertices, indices).map_err(|_| WireError::InvalidGeneratedGeometry)
    }
}

fn read_vertex(input: &mut Reader<'_>) -> Result<UiVertex, WireError> {
    Ok(UiVertex {
        position: <[f32; 3]>::read(input)?,
        normal: <[f32; 3]>::read(input)?,
        uv: <[f32; 2]>::read(input)?,
        extra_uv: UiExtraUv {
            uv0_zw: <[f32; 2]>::read(input)?,
            uv1: <[f32; 4]>::read(input)?,
        },
        color: <[f32; 4]>::read(input)?,
    })
}
