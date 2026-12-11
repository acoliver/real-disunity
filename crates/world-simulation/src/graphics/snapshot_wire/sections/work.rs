//! Ordered replay including references to batch and renderer-list tables.
use super::super::codec::MAX_ITEMS;
use super::super::scene_parts::read_kind;
use super::{
    GraphicsSnapshot, OffscreenWork, Reader, Section, Sections, SnapshotWrite, Tag, Wire,
    WireError, Writer,
};

pub(super) const SECTION: Section = Section::core(*b"WORK", 3, write, read);
const REFERENCE: u8 = u8::MAX;
const INLINE_TABLE_OPCODE: [u8; 3] = [13, 14, 23];

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    out.count(snapshot.work.len(), MAX_ITEMS)?;
    let mut batch_row = 0;
    let mut list_row = 0;
    for work in &snapshot.work {
        match work {
            OffscreenWork::DrawMeshBatch { .. } => {
                write_ref(out, super::batc::SECTION.tag, &mut batch_row)?;
            }
            OffscreenWork::CreateRendererList { .. } | OffscreenWork::DrawRendererList { .. } => {
                write_ref(out, super::list::SECTION.tag, &mut list_row)?;
            }
            record => record.write(out)?,
        }
    }
    Ok(())
}

fn write_ref(out: &mut Writer, tag: Tag, row: &mut u32) -> Result<(), WireError> {
    REFERENCE.write(out)?;
    tag.write(out)?;
    row.write(out)?;
    *row += 1;
    Ok(())
}

fn read(
    sections: &Sections<'_>,
    snapshot: &mut GraphicsSnapshot,
    input: &mut Reader<'_>,
) -> Result<(), WireError> {
    let count = input.count(MAX_ITEMS)?;
    let mut batches = Rows::new(&super::batc::SECTION);
    let mut lists = Rows::new(&super::list::SECTION);
    let mut work_rows = Vec::with_capacity(count);
    for ordinal in 0..count {
        let work = match u8::read(input)? {
            REFERENCE => match Tag::read(input)? {
                tag if tag == batches.section.tag => {
                    super::batc::read(batches.next(sections, input)?)?
                }
                tag if tag == lists.section.tag => super::list::read(lists.next(sections, input)?)?,
                tag => return Err(WireError::UnsupportedRequiredSection { tag }),
            },
            kind if INLINE_TABLE_OPCODE.contains(&kind) => {
                return Err(WireError::InvalidSectionRow {
                    tag: SECTION.tag,
                    row: u32::try_from(ordinal).map_err(|_| WireError::TooLong)?,
                });
            }
            kind => read_kind(kind, input)?,
        };
        work_rows.push(work);
    }
    if batches.finish()? {
        sections.apply_batch_columns(&mut work_rows)?;
    }
    lists.finish()?;
    snapshot.work = work_rows.into();
    Ok(())
}

struct Rows<'a> {
    section: &'static Section,
    input: Option<Reader<'a>>,
    len: usize,
    next: usize,
}

impl<'a> Rows<'a> {
    const fn new(section: &'static Section) -> Self {
        Self {
            section,
            input: None,
            len: 0,
            next: 0,
        }
    }

    fn next(
        &mut self,
        sections: &Sections<'a>,
        work: &mut Reader<'_>,
    ) -> Result<&mut Reader<'a>, WireError> {
        let row = u32::read(work)?;
        if self.input.is_none() {
            let mut input = sections.open(self.section)?;
            self.len = input.count(MAX_ITEMS)?;
            self.input = Some(input);
        }
        let tag = self.section.tag;
        if row as usize != self.next || self.next == self.len {
            return Err(WireError::InvalidSectionRow { tag, row });
        }
        self.next += 1;
        self.input.as_mut().ok_or(WireError::MissingSection { tag })
    }

    fn finish(self) -> Result<bool, WireError> {
        let Some(rows) = self.input else {
            return Ok(false);
        };
        if self.next != self.len {
            return Err(WireError::InvalidSectionRow {
                tag: self.section.tag,
                row: u32::try_from(self.next).map_err(|_| WireError::TooLong)?,
            });
        }
        rows.finish()?;
        Ok(true)
    }
}
