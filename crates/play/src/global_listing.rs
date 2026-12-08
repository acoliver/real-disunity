//! The textures the world's globals held at a piece of offscreen work.

use std::collections::BTreeMap;
use std::sync::Arc;

/// The textures the world's globals held when one piece of work was mapped, as `name: kind`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalListing {
    /// The frame the work belongs to, counting from zero: a flush the managed engine asked for
    /// during a frame's script update, or that frame's own snapshot.
    pub frame: u64,
    /// `flush` or `frame`.
    pub source: &'static str,
    pub textures: Arc<[String]>,
}

impl GlobalListing {
    pub(crate) fn from_counts(
        frame: u64,
        source: &'static str,
        counts: &BTreeMap<String, usize>,
        prior: Option<&Self>,
    ) -> Self {
        let textures = match prior {
            Some(prior) if prior.textures.iter().eq(counts.keys()) => Arc::clone(&prior.textures),
            _ => counts.keys().cloned().collect(),
        };
        Self {
            frame,
            source,
            textures,
        }
    }

    /// The listing as a report line.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "globals at a {} of frame {}: {}",
            self.source,
            self.frame,
            self.textures.join(", ")
        )
    }
}
