//! Section registration and snapshot assembly. Each entry owns its payload version.
use super::codec::{Reader, Wire, Writer};
use super::frame::{Frame, Tag};
use super::{GraphicsSnapshot, OffscreenWork, WireError};

type Write = fn(&SnapshotWrite<'_>, &mut Writer) -> Result<(), WireError>;
type ReadCore = fn(&Sections<'_>, &mut GraphicsSnapshot, &mut Reader<'_>) -> Result<(), WireError>;
type ApplyColumn = fn(&mut Reader<'_>, &mut [OffscreenWork]) -> Result<(), WireError>;

struct Section {
    tag: Tag,
    version: u16,
    write: Write,
    read: Read,
}

enum Read {
    Core(ReadCore),
    Table,
    BatchColumn(ApplyColumn),
}

impl Section {
    const fn core(tag: Tag, version: u16, write: Write, read: ReadCore) -> Self {
        Self {
            tag,
            version,
            write,
            read: Read::Core(read),
        }
    }

    const fn table(tag: Tag, version: u16, write: Write) -> Self {
        Self {
            tag,
            version,
            write,
            read: Read::Table,
        }
    }

    const fn batch_column(tag: Tag, version: u16, write: Write, apply: ApplyColumn) -> Self {
        Self {
            tag,
            version,
            write,
            read: Read::BatchColumn(apply),
        }
    }

    const fn owner(&self) -> Option<Tag> {
        match self.read {
            Read::BatchColumn(_) => Some(*b"BATC"),
            _ => None,
        }
    }
}

macro_rules! field {
    ($tag:literal, $field:ident) => {
        use super::{GraphicsSnapshot, Reader, Section, Sections, Wire, WireError, Writer};
        pub(super) const SECTION: Section = Section::core(*$tag, 1, write, read);

        fn write(snapshot: &super::SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
            snapshot.$field.write(out)
        }

        fn read(
            _: &Sections<'_>,
            snapshot: &mut GraphicsSnapshot,
            input: &mut Reader<'_>,
        ) -> Result<(), WireError> {
            snapshot.$field = Wire::read(input)?;
            Ok(())
        }
    };
}

macro_rules! register {
    ($($module:ident;)*) => {
        $(mod $module;)*
        const REGISTRY: &[Section] = &[$($module::SECTION,)*];
    };
}

register! {
    batc;
    bflg;
    blst;
    blyr;
    bspl;
    camr;
    cbuf;
    cnvs;
    cshd;
    deps;
    envr;
    glob;
    gmsh;
    lght;
    list;
    matl;
    mesh;
    rend;
    rtex;
    sets;
    shdr;
    work;
}

pub(super) fn version(tag: Tag) -> Option<u16> {
    REGISTRY
        .binary_search_by_key(&tag, |section| section.tag)
        .ok()
        .map(|index| REGISTRY[index].version)
}

const _: () = {
    let mut index = 1;
    while index < REGISTRY.len() {
        assert!(
            u32::from_be_bytes(REGISTRY[index - 1].tag) < u32::from_be_bytes(REGISTRY[index].tag)
        );
        index += 1;
    }
};

struct SnapshotWrite<'a> {
    snapshot: &'a GraphicsSnapshot,
    batch_rows: usize,
    list_rows: usize,
}

impl<'a> SnapshotWrite<'a> {
    fn new(snapshot: &'a GraphicsSnapshot) -> Self {
        let mut batch_rows = 0;
        let mut list_rows = 0;
        for record in &snapshot.work {
            match record {
                OffscreenWork::DrawMeshBatch { .. } => batch_rows += 1,
                OffscreenWork::CreateRendererList { .. }
                | OffscreenWork::DrawRendererList { .. } => list_rows += 1,
                _ => {}
            }
        }
        Self {
            snapshot,
            batch_rows,
            list_rows,
        }
    }
}

impl std::ops::Deref for SnapshotWrite<'_> {
    type Target = GraphicsSnapshot;

    fn deref(&self) -> &Self::Target {
        self.snapshot
    }
}

pub(super) fn write(snapshot: &GraphicsSnapshot, out: &mut Writer) -> Result<(), WireError> {
    let snapshot = SnapshotWrite::new(snapshot);
    for section in REGISTRY {
        section.tag.write(out)?;
        section.version.write(out)?;
        out.length_prefixed(super::MAX_SNAPSHOT_BYTES, |out| {
            (section.write)(&snapshot, out)
        })?;
    }
    Ok(())
}

/// Encodes every section of the take, writing payloads only for changed revisions.
///
/// # Errors
/// As [`super::encode`].
pub fn encode_take(
    take: &crate::graphics::RevisionedSnapshot,
    serial: u64,
    base: Option<(u64, &crate::graphics::SectionRevisions)>,
) -> Result<Vec<u8>, WireError> {
    let base = base.filter(|(serial, _)| *serial != 0);
    let mut out =
        super::delta::start_frame(serial, base.map_or(0, |(serial, _)| serial), REGISTRY.len())?;
    let snapshot = SnapshotWrite::new(&take.snapshot);
    for section in REGISTRY {
        let revision = take.revisions.for_tag(section.tag);
        if base.is_some_and(|(_, previous)| previous.for_tag(section.tag) == revision) {
            super::delta::write_same(&mut out, section.tag, revision)?;
        } else {
            #[cfg(test)]
            super::payload_counts::encoded(section.tag);
            super::delta::write_full(&mut out, section.tag, section.version, revision, |out| {
                (section.write)(&snapshot, out)
            })?;
        }
    }
    Ok(out.into_bytes())
}

pub(super) fn read(frame: Frame<'_>) -> Result<GraphicsSnapshot, WireError> {
    let sections = Sections::new(frame)?;
    let mut snapshot = GraphicsSnapshot::default();
    for section in REGISTRY {
        sections.read_core(section, &mut snapshot)?;
    }
    Ok(snapshot)
}

pub(super) fn read_updated(
    frame: Frame<'_>,
    mut snapshot: GraphicsSnapshot,
    changed: &std::collections::BTreeSet<Tag>,
) -> Result<GraphicsSnapshot, WireError> {
    let sections = Sections::new(frame)?;
    for section in REGISTRY {
        // Delta frames enumerate the entire current registry, including tables.
        sections.open(section)?;
        if changed.contains(&section.tag) {
            if let Some(owner) = delta_owner(section)
                && !changed.contains(&owner)
            {
                return Err(WireError::InconsistentSection {
                    tag: section.tag,
                    owner,
                });
            }
            #[cfg(test)]
            super::payload_counts::decoded(section.tag);
            sections.read_core(section, &mut snapshot)?;
        }
    }
    Ok(snapshot)
}

fn delta_owner(section: &Section) -> Option<Tag> {
    match &section.tag {
        b"MESH" | b"GMSH" => Some(*b"REND"),
        b"BATC" | b"LIST" => Some(*b"WORK"),
        _ => section.owner(),
    }
}

struct Sections<'a> {
    frame: Frame<'a>,
    dependencies: deps::Dependencies<'a>,
}

impl<'a> Sections<'a> {
    fn new(frame: Frame<'a>) -> Result<Self, WireError> {
        let section = &deps::SECTION;
        let dependencies = deps::Dependencies::read(frame.require(section.tag, section.version)?)?;
        let sections = Self {
            frame,
            dependencies,
        };
        sections.check_dependencies(section.tag, &mut [false; REGISTRY.len()])?;
        Ok(sections)
    }

    fn read_core(
        &self,
        section: &Section,
        snapshot: &mut GraphicsSnapshot,
    ) -> Result<(), WireError> {
        if let Read::Core(read) = section.read {
            let mut input = self.open(section)?;
            read(self, snapshot, &mut input)?;
            input.finish()?;
        }
        Ok(())
    }

    fn open(&self, section: &Section) -> Result<Reader<'a>, WireError> {
        let input = self.frame.require(section.tag, section.version)?;
        self.check_dependencies(section.tag, &mut [false; REGISTRY.len()])?;
        Ok(input)
    }

    fn check_dependencies(
        &self,
        tag: Tag,
        visited: &mut [bool; REGISTRY.len()],
    ) -> Result<(), WireError> {
        for required in self.dependencies.required_by(tag) {
            let index = REGISTRY
                .binary_search_by_key(&required, |section| section.tag)
                .map_err(|_| WireError::UnsupportedRequiredSection { tag: required })?;
            if !visited[index] {
                visited[index] = true;
                let required = &REGISTRY[index];
                self.frame.require(required.tag, required.version)?;
                self.check_dependencies(required.tag, visited)?;
            }
        }
        Ok(())
    }

    fn apply_batch_columns(&self, work: &mut [OffscreenWork]) -> Result<(), WireError> {
        for section in REGISTRY {
            if let Read::BatchColumn(apply) = section.read {
                let mut input = self.open(section)?;
                apply(&mut input, work)?;
                input.finish()?;
            }
        }
        Ok(())
    }
}
