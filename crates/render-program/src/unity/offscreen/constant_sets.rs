//! The value sets a draw's constant block is packed from, highest first: the batch's own values,
//! the draw's layers with the globals among them, and the sizes of the textures it reads.

use std::ops::Range;

use crate::layers::Layers;
use crate::properties::{PropertySet, lookup};
use crate::unity::buffers::BufferLayout;

use super::dots::{DotsDraw, UniformOverrides};
use super::error::OffscreenError;
use super::frame::UndeclaredTextures;
use super::packed_blocks::member_names;
use super::steps::MAX_DRAW_LAYERS;
use super::texel_size;
use super::textures::TextureTable;

/// The sets one buffer of one draw is packed from. Owns the sets the draw derives.
pub(super) struct DerivedSets {
    texel_sizes: PropertySet,
    dots: Option<PropertySet>,
    /// Whether the batch's set holds only values that no global can change.
    dots_fixed: bool,
    /// Whether visibility derives its main-light bit from the globals.
    dots_reads_globals: bool,
}

/// The slots of a stack below the batch's: the layers, then the sizes of the textures.
fn lower_sets<'a>(
    texel_sizes: &'a PropertySet,
    layers: Layers<'a>,
) -> ([&'a PropertySet; MAX_DRAW_LAYERS + 2], usize) {
    let held = layers.as_slice();
    let mut sets = [texel_sizes; MAX_DRAW_LAYERS + 2];
    for (set, layer) in sets[1..].iter_mut().zip(held) {
        *set = &layer.values;
    }
    (sets, held.len() + 2)
}

impl DerivedSets {
    pub(super) fn new(
        textures: (&TextureTable, UndeclaredTextures),
        (layers, dots): (Layers<'_>, Option<DotsDraw<'_>>),
        buffer: &BufferLayout,
    ) -> Result<Self, OffscreenError> {
        let texel_sizes = texel_size::texel_sizes(textures.0, textures.1, &layers, buffer);
        let (sets, end) = lower_sets(&texel_sizes, layers);
        let derived = dots
            .map(|dots| dots.values(buffer, &sets[1..end]))
            .transpose()?;
        let dots_fixed = match dots {
            Some(dots) => matches!(
                dots.uniform_overrides(buffer)?,
                UniformOverrides::Visibility | UniformOverrides::Metadata(_)
            ),
            None => false,
        };
        // The last two layers are the globals and the declared defaults below them.
        let above_globals = &sets[1..1 + end.saturating_sub(4)];
        let dots_reads_globals = dots.is_some_and(|dots| {
            matches!(
                dots.uniform_overrides(buffer),
                Ok(UniformOverrides::Visibility)
            ) && lookup(above_globals, "unity_LightData").is_none()
        });
        Ok(Self {
            texel_sizes,
            dots: derived,
            dots_fixed,
            dots_reads_globals,
        })
    }

    pub(super) fn stack<'a>(&'a self, layers: Layers<'a>) -> SetStack<'a> {
        let (mut sets, end) = lower_sets(&self.texel_sizes, layers);
        let start = if let Some(set) = &self.dots {
            sets[0] = set;
            0
        } else {
            1
        };
        // The last two layers are the globals and the declared defaults below them.
        let globals = end.saturating_sub(4);
        SetStack {
            sets,
            values: start..end,
            above_globals: usize::from(!self.dots_fixed)..1 + globals,
            dots_reads_globals: self.dots_reads_globals,
        }
    }
}

/// The sets in the order a block is packed from.
pub(super) struct SetStack<'a> {
    sets: [&'a PropertySet; MAX_DRAW_LAYERS + 2],
    values: Range<usize>,
    above_globals: Range<usize>,
    dots_reads_globals: bool,
}

impl SetStack<'_> {
    pub(super) fn values(&self) -> &[&PropertySet] {
        &self.sets[self.values.clone()]
    }

    /// Whether the globals, or a layer below them, can supply a member of `buffer`, so that
    /// a change of a global value can change the packed bytes.
    pub(super) fn reads_globals(&self, buffer: &BufferLayout) -> bool {
        self.dots_reads_globals || {
            let above = &self.sets[self.above_globals.clone()];
            member_names(buffer).any(|name| name.is_none_or(|name| lookup(above, name).is_none()))
        }
    }
}
