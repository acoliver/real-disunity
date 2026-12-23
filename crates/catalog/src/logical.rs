use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;
use worldrunner_package::DirHandle;

static NEXT_CATALOG_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
/// Identity of one immutable logical catalog revision.
pub struct CatalogId(u64);

impl fmt::Display for CatalogId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "catalog-{}", self.0)
    }
}

#[derive(Clone, Debug)]
/// Caller-defined descriptor and its source context under a string key.
pub struct LogicalEntry<K> {
    pub key: String,
    pub kind: K,
    pub descriptor: String,
    pub source: DirHandle,
    pub index_name: String,
}

#[derive(Clone, Debug)]
/// Resolved descriptor with the source context and revision that selected it.
pub struct ResolvedResource<K> {
    pub descriptor: String,
    pub source: DirHandle,
    pub index_name: String,
    pub revision: CatalogId,
    pub kind: K,
}

/// Mutable builder whose later entry for a key replaces an earlier entry.
pub struct LogicalCatalogBuilder<K> {
    entries: BTreeMap<String, LogicalEntry<K>>,
    base: Option<CatalogId>,
}

impl<K> LogicalCatalogBuilder<K> {
    /// Creates an empty builder.
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            base: None,
        }
    }

    /// Inserts or replaces the entry for its key.
    pub fn add(&mut self, entry: LogicalEntry<K>) {
        self.entries.insert(entry.key.clone(), entry);
    }

    /// Removes an entry and reports whether the key existed.
    pub fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    /// Freezes the entries into a catalog with its own revision identity.
    pub fn finish(self) -> LogicalCatalog<K> {
        LogicalCatalog {
            entries: self.entries,
            id: CatalogId(NEXT_CATALOG_ID.fetch_add(1, Ordering::Relaxed)),
            base: self.base,
        }
    }
}

impl<K> Default for LogicalCatalogBuilder<K> {
    fn default() -> Self {
        Self::new()
    }
}

/// Immutable set of logical descriptors at one revision.
pub struct LogicalCatalog<K> {
    entries: BTreeMap<String, LogicalEntry<K>>,
    id: CatalogId,
    base: Option<CatalogId>,
}

impl<K> LogicalCatalog<K> {
    /// Returns this catalog's unique revision identity.
    pub fn id(&self) -> CatalogId {
        self.id
    }

    /// Returns the base revision from which this catalog was revised.
    pub fn base(&self) -> Option<CatalogId> {
        self.base
    }

    /// Returns whether the catalog contains `key`.
    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns the number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the catalog has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K: Clone> LogicalCatalog<K> {
    /// Starts a builder seeded with this catalog's entries.
    pub fn revise(&self) -> LogicalCatalogBuilder<K> {
        LogicalCatalogBuilder {
            entries: self.entries.clone(),
            base: Some(self.id),
        }
    }

    /// Resolves a key only when its caller-defined kind matches.
    pub fn resolve(&self, key: &str, kind: &K) -> Result<ResolvedResource<K>, LogicalCatalogError>
    where
        K: PartialEq + fmt::Debug,
    {
        let entry = self
            .entries
            .get(key)
            .ok_or_else(|| LogicalCatalogError::NotFound {
                key: key.to_owned(),
                revision: self.id,
            })?;
        if entry.kind != *kind {
            return Err(LogicalCatalogError::WrongKind {
                key: key.to_owned(),
                revision: self.id,
                expected: format!("{kind:?}"),
                actual: format!("{:?}", entry.kind),
            });
        }
        Ok(ResolvedResource {
            descriptor: entry.descriptor.clone(),
            source: entry.source.clone(),
            index_name: entry.index_name.clone(),
            revision: self.id,
            kind: entry.kind.clone(),
        })
    }
}

/// Failure to resolve a key in one catalog revision.
#[derive(Debug, Error)]
pub enum LogicalCatalogError {
    #[error("key {key:?} is not present in revision {revision}")]
    NotFound { key: String, revision: CatalogId },
    #[error("key {key:?} in revision {revision} has kind {actual}, not {expected}")]
    WrongKind {
        key: String,
        revision: CatalogId,
        expected: String,
        actual: String,
    },
}
