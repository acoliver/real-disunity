use std::fmt;

use crate::error::SourceError;

/// Normalised path inside a mount table, held as segments.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VirtualPath {
    segments: Vec<String>,
}

impl VirtualPath {
    /// Parses a path, rejecting one that climbs above the root.
    pub fn parse(raw: &str) -> Result<Self, SourceError> {
        let mut segments = Vec::new();
        for part in raw.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if segments.pop().is_none() {
                        return Err(SourceError::PathEscapesRoot(raw.to_owned()));
                    }
                }
                segment => segments.push(segment.to_owned()),
            }
        }
        Ok(Self { segments })
    }

    /// Returns the empty path.
    pub const fn root() -> Self {
        Self {
            segments: Vec::new(),
        }
    }

    /// Returns the path's segments.
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// Returns whether the path is empty.
    pub const fn is_root(&self) -> bool {
        self.segments.is_empty()
    }

    /// Returns the segments joined with slashes.
    pub fn as_str(&self) -> String {
        self.segments.join("/")
    }

    /// Returns whether this path equals or contains the other.
    pub fn is_prefix_of(&self, other: &Self) -> bool {
        other.segments.len() >= self.segments.len()
            && other.segments[..self.segments.len()] == self.segments[..]
    }

    /// Returns the part below the prefix, if the prefix contains this path.
    pub fn relative_to(&self, prefix: &Self) -> Option<Self> {
        if !prefix.is_prefix_of(self) {
            return None;
        }
        Some(Self {
            segments: self.segments[prefix.segments.len()..].to_vec(),
        })
    }

    /// Appends a relative path that may not climb above this one.
    pub fn join(&self, relative: &str) -> Result<Self, SourceError> {
        // Parse the relative path on its own first, so a `..` in it can
        // never climb above this path's base.
        let relative = Self::parse(relative)?;
        let mut segments = self.segments.clone();
        segments.extend(relative.segments);
        Ok(Self { segments })
    }
}

impl fmt::Display for VirtualPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.as_str())
    }
}
