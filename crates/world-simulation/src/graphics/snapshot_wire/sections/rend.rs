use super::super::codec::MAX_ITEMS;
use super::{
    GraphicsSnapshot, Reader, Section, Sections, SnapshotWrite, Tag, Wire, WireError, Writer,
};
use crate::graphics::{RendererMesh, RendererView};

pub(super) const SECTION: Section = Section::core(*b"REND", 1, write, read);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    out.count(snapshot.renderers.len(), MAX_ITEMS)?;
    for row in &snapshot.renderers {
        row.local_to_world.write(out)?;
        match row.mesh {
            RendererMesh::Asset(_) => out.raw(b"MESH"),
            RendererMesh::Generated { .. } => out.raw(b"GMSH"),
        }
        row.layer.write(out)?;
        row.rendering_layer_mask.write(out)?;
        row.shadow_casting_mode.write(out)?;
        row.materials.write(out)?;
        row.render_queue.write(out)?;
        row.sorting_layer.write(out)?;
        row.sorting_order.write(out)?;
        row.property_block.write(out)?;
        row.slot_blocks.write(out)?;
    }
    Ok(())
}

fn read(
    sections: &Sections<'_>,
    snapshot: &mut GraphicsSnapshot,
    input: &mut Reader<'_>,
) -> Result<(), WireError> {
    let count = input.count(MAX_ITEMS)?;
    let mut rows = Vec::with_capacity(count);
    let mut assets = Provider::new(&super::mesh::SECTION);
    let mut generated = Provider::new(&super::gmsh::SECTION);
    for row in 0..count {
        let row = u32::try_from(row).map_err(|_| WireError::TooLong)?;
        let local_to_world = <[f32; 16]>::read(input)?;
        let mesh = match Tag::read(input)? {
            tag if tag == assets.section.tag => super::mesh::read(assets.next(sections, row)?)?,
            tag if tag == generated.section.tag => {
                super::gmsh::read(generated.next(sections, row)?)?
            }
            tag => return Err(WireError::UnsupportedRequiredSection { tag }),
        };
        rows.push(RendererView {
            local_to_world,
            mesh,
            layer: u32::read(input)?,
            rendering_layer_mask: u32::read(input)?,
            shadow_casting_mode: u32::read(input)?,
            materials: Wire::read(input)?,
            render_queue: Wire::read(input)?,
            sorting_layer: i32::read(input)?,
            sorting_order: i32::read(input)?,
            property_block: Wire::read(input)?,
            slot_blocks: Wire::read(input)?,
        });
    }
    assets.finish()?;
    generated.finish()?;
    snapshot.renderers = rows.into();
    Ok(())
}

struct Provider<'a> {
    section: &'static Section,
    input: Option<Reader<'a>>,
    remaining: usize,
}

impl<'a> Provider<'a> {
    const fn new(section: &'static Section) -> Self {
        Self {
            section,
            input: None,
            remaining: 0,
        }
    }

    fn next(&mut self, sections: &Sections<'a>, index: u32) -> Result<&mut Reader<'a>, WireError> {
        let tag = self.section.tag;
        if self.input.is_none() {
            let mut input = sections.open(self.section)?;
            self.remaining = input.count(MAX_ITEMS)?;
            self.input = Some(input);
        }
        let input = self
            .input
            .as_mut()
            .ok_or(WireError::MissingSection { tag })?;
        if self.remaining == 0 {
            return Err(WireError::InvalidSectionRow { tag, row: index });
        }
        let row = u32::read(input)?;
        if row != index {
            return Err(WireError::InvalidSectionRow { tag, row });
        }
        self.remaining -= 1;
        Ok(input)
    }

    fn finish(self) -> Result<(), WireError> {
        if let Some(mut input) = self.input {
            if self.remaining != 0 {
                let row = u32::read(&mut input)?;
                return Err(WireError::InvalidSectionRow {
                    tag: self.section.tag,
                    row,
                });
            }
            input.finish()?;
        }
        Ok(())
    }
}
