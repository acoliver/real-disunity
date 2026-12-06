use super::{Reader, Section, SnapshotWrite, Wire, WireError, Writer};
use crate::graphics::{GeneratedColour, RendererMesh};

pub(super) const SECTION: Section = Section::table(*b"GMSH", 1, write);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    let count = snapshot.renderers.iter().filter(|row| matches!(row.mesh, RendererMesh::Generated { .. })).count();
    out.count(count, super::super::codec::MAX_ITEMS)?;
    for (index, row) in snapshot.renderers.iter().enumerate() {
        if let RendererMesh::Generated { component, geometry, tint, colour, sort_origin } = &row.mesh {
            u32::try_from(index).map_err(|_| WireError::TooLong)?.write(out)?;
            match colour {
                GeneratedColour::CanvasGamma => 1_u8,
                GeneratedColour::Linear => 2_u8,
            }.write(out)?;
            component.write(out)?;
            sort_origin.write(out)?;
            tint.write(out)?;
            geometry.write(out)?;
        }
    }
    Ok(())
}

pub(super) fn read(input: &mut Reader<'_>) -> Result<RendererMesh, WireError> {
    let colour = match u8::read(input)? {
        1 => GeneratedColour::CanvasGamma,
        2 => GeneratedColour::Linear,
        tag => return Err(WireError::UnknownTag(u32::from(tag))),
    };
    Ok(RendererMesh::Generated {
        colour,
        component: Wire::read(input)?,
        sort_origin: Wire::read(input)?,
        tint: Wire::read(input)?,
        geometry: std::sync::Arc::new(Wire::read(input)?),
    })
}
