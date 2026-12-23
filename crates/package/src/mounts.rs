use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::dir::DirHandle;
use crate::error::SourceError;
use crate::host::HostFs;
use crate::paths::VirtualPath;
use crate::zip::{ZipIndex, ZipLimits};

/// Stable identifier used to remove one mount from a table.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MountId(u64);

impl fmt::Display for MountId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "mount {}", self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Positions a mount relative to the existing ordered table.
pub enum MountPlacement {
    Top,
    Bottom,
    Above(MountId),
    Below(MountId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Controls whether a host directory mount accepts mutations.
pub enum MountAccess {
    ReadWrite,
    ReadOnly,
}

pub(crate) enum MountKind {
    Directory {
        root: PathBuf,
        read_only: bool,
    },
    Zip {
        handle: DirHandle,
        name: String,
        index: Arc<ZipIndex>,
    },
    Handle {
        target: DirHandle,
    },
}

pub(crate) struct MountInstance {
    pub(crate) path: VirtualPath,
    pub(crate) kind: MountKind,
}

impl MountInstance {
    pub(crate) fn label(&self) -> String {
        match &self.kind {
            MountKind::Directory { root, .. } => root.to_string_lossy().into_owned(),
            MountKind::Zip { name, .. } => name.clone(),
            MountKind::Handle { target } => target.base().to_string(),
        }
    }
}

struct TableMount {
    id: MountId,
    level: i64,
    instance: Arc<MountInstance>,
}

/// Owns mounts and creates handles fixed to the table's current mount set.
pub struct MountTable {
    host: Arc<dyn HostFs>,
    mounts: Vec<TableMount>,
    next_id: u64,
}

impl MountTable {
    /// Creates an empty table backed by the supplied host file system.
    pub fn new(host: Arc<dyn HostFs>) -> Self {
        Self {
            host,
            mounts: Vec::new(),
            next_id: 1,
        }
    }

    /// Mounts a host directory at a virtual path.
    pub fn mount_dir(
        &mut self,
        path: &str,
        root: impl AsRef<Path>,
        access: MountAccess,
        placement: MountPlacement,
    ) -> Result<MountId, SourceError> {
        self.insert(
            VirtualPath::parse(path)?,
            MountKind::Directory {
                root: root.as_ref().to_path_buf(),
                read_only: matches!(access, MountAccess::ReadOnly),
            },
            placement,
        )
    }

    /// Creates a handle over one host directory without adding a table mount.
    pub fn host_dir(&self, root: impl AsRef<Path>, access: MountAccess) -> DirHandle {
        let mount = Arc::new(MountInstance {
            path: VirtualPath::root(),
            kind: MountKind::Directory {
                root: root.as_ref().to_path_buf(),
                read_only: matches!(access, MountAccess::ReadOnly),
            },
        });
        DirHandle::from_mounts_with_flag(
            self.host.clone(),
            VirtualPath::root(),
            vec![mount],
            matches!(access, MountAccess::ReadOnly),
        )
    }

    /// Mounts a fixed directory handle at another virtual path.
    pub fn mount_handle(
        &mut self,
        path: &str,
        handle: &DirHandle,
        placement: MountPlacement,
    ) -> Result<MountId, SourceError> {
        self.insert(
            VirtualPath::parse(path)?,
            MountKind::Handle {
                target: handle.clone(),
            },
            placement,
        )
    }

    /// Mounts an archive opened through an existing directory handle.
    pub fn mount_zip(
        &mut self,
        path: &str,
        source: &DirHandle,
        name: &str,
        placement: MountPlacement,
        limits: ZipLimits,
    ) -> Result<MountId, SourceError> {
        let path = VirtualPath::parse(path)?;
        let mut stream = source.open_file(name)?;
        let index = ZipIndex::load_from_reader(&mut stream, &limits)?;
        self.insert(
            path,
            MountKind::Zip {
                handle: source.clone(),
                name: name.to_owned(),
                index: Arc::new(index),
            },
            placement,
        )
    }

    /// Removes the mount identified by `id` once.
    pub fn unmount(&mut self, id: MountId) -> Result<(), SourceError> {
        let Some(position) = self.mounts.iter().position(|mount| mount.id == id) else {
            return Err(SourceError::MountNotFound(id));
        };
        self.mounts.remove(position);
        Ok(())
    }

    /// Creates a handle narrowed to `path` over the current mounts.
    pub fn open(&self, path: &str) -> Result<DirHandle, SourceError> {
        Ok(DirHandle::from_mounts(
            self.host.clone(),
            VirtualPath::parse(path)?,
            self.sorted_mounts(),
        ))
    }

    /// Creates a handle over the current mounts from the virtual root.
    pub fn root(&self) -> DirHandle {
        DirHandle::from_mounts(self.host.clone(), VirtualPath::root(), self.sorted_mounts())
    }

    fn insert(
        &mut self,
        path: VirtualPath,
        kind: MountKind,
        placement: MountPlacement,
    ) -> Result<MountId, SourceError> {
        let level = self.resolve_level(placement)?;
        let id = MountId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| SourceError::InvalidData("mount id overflows".to_owned()))?;
        self.mounts.push(TableMount {
            id,
            level,
            instance: Arc::new(MountInstance { path, kind }),
        });
        Ok(id)
    }

    fn resolve_level(&self, placement: MountPlacement) -> Result<i64, SourceError> {
        match placement {
            MountPlacement::Top => self
                .mounts
                .iter()
                .map(|mount| mount.level)
                .max()
                .unwrap_or(0)
                .checked_add(1),
            MountPlacement::Bottom => self
                .mounts
                .iter()
                .map(|mount| mount.level)
                .min()
                .unwrap_or(0)
                .checked_sub(1),
            MountPlacement::Above(id) => self.anchor_level(id)?.checked_add(1),
            MountPlacement::Below(id) => self.anchor_level(id)?.checked_sub(1),
        }
        .ok_or_else(|| SourceError::InvalidData("mount level overflows".to_owned()))
    }

    fn anchor_level(&self, id: MountId) -> Result<i64, SourceError> {
        self.mounts
            .iter()
            .find(|mount| mount.id == id)
            .map(|mount| mount.level)
            .ok_or(SourceError::MountNotFound(id))
    }

    fn sorted_mounts(&self) -> Vec<Arc<MountInstance>> {
        let mut mounts = self.mounts.iter().collect::<Vec<_>>();
        mounts.sort_by(|left, right| {
            right
                .level
                .cmp(&left.level)
                .then_with(|| {
                    right
                        .instance
                        .path
                        .segments()
                        .len()
                        .cmp(&left.instance.path.segments().len())
                })
                .then_with(|| left.id.cmp(&right.id))
        });
        mounts
            .into_iter()
            .map(|mount| Arc::clone(&mount.instance))
            .collect()
    }
}
