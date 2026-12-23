use std::error::Error as StdError;
use std::fmt;
use std::io;
use thiserror::Error;

use crate::mounts::MountId;
use crate::paths::VirtualPath;

/// Cause of a failed lookup: the host, or a mounted source.
#[derive(Debug)]
pub enum LookupSource {
    Io(io::Error),
    Zip(Box<SourceError>),
}

impl fmt::Display for LookupSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Zip(error) => write!(formatter, "{error}"),
        }
    }
}

impl StdError for LookupSource {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Zip(error) => Some(error.as_ref()),
        }
    }
}

impl LookupSource {
    fn kind(&self) -> io::ErrorKind {
        match self {
            Self::Io(error) => error.kind(),
            Self::Zip(error) => kind_of(error),
        }
    }
}

fn kind_of(error: &SourceError) -> io::ErrorKind {
    match error {
        SourceError::NotFound(_) | SourceError::MountNotFound(_) => io::ErrorKind::NotFound,
        SourceError::PermissionDenied(_) => io::ErrorKind::PermissionDenied,
        SourceError::IsDirectory(_)
        | SourceError::PathEscapesRoot(_)
        | SourceError::InvalidVirtualPath(..) => io::ErrorKind::InvalidInput,
        SourceError::Lookup { source, .. } => source.kind(),
        SourceError::Unsupported(_) => io::ErrorKind::Unsupported,
        SourceError::Io(inner) => inner.kind(),
        SourceError::LimitExceeded(_) | SourceError::InvalidData(_) => io::ErrorKind::InvalidData,
    }
}

/// Failure to mount, find, read or write a file source.
#[derive(Debug, Error)]
pub enum SourceError {
    #[error("virtual path {0:?} escapes the root")]
    PathEscapesRoot(String),
    #[error("virtual path {0:?} is not valid: {1}")]
    InvalidVirtualPath(String, String),
    #[error("mount {0} is not present")]
    MountNotFound(MountId),
    #[error("path {0} was not found")]
    NotFound(VirtualPath),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("lookup of {path} in {mount} (member {member}) failed: {source}")]
    Lookup {
        path: VirtualPath,
        mount: String,
        member: String,
        #[source]
        source: LookupSource,
    },
    #[error("unsupported archive feature: {0}")]
    Unsupported(&'static str),
    #[error("archive or entry limit exceeded: {0}")]
    LimitExceeded(&'static str),
    #[error("archive data is damaged: {0}")]
    InvalidData(String),
    #[error("{0} is a directory, not a file")]
    IsDirectory(VirtualPath),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

impl From<SourceError> for io::Error {
    fn from(error: SourceError) -> io::Error {
        io::Error::new(kind_of(&error), error)
    }
}
