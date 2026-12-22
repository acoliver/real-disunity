//! Whether a prepared draw samples what the frame resolved for the pass it records into.
//!
//! The frame's checked compile resolves every read a pass declares to the texture, subresource
//! and version the pass samples ([`PrepareContext::sampled_reads`]). A draw keeps the textures its
//! imports lent when it was prepared, possibly in an earlier frame or for another backing. Before
//! a feature records a kept draw, the pass compares each binding the feature maps to a declared
//! read with what this frame resolved: the same texture, the same mips of the same layer and a 2D
//! view keep the draw, whatever version the frame's writers made this time, and anything else
//! means the draw was prepared for another backing or range and must be prepared again.
use super::PassTarget;
use super::pass_target::refusal;
use worldrunner_render_post::{FrameError, PrepareContext, ResourceRef, SampledRead};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{ImportedTexture, PreparedProgramDraw};

/// How a prepared draw's lent textures compare with what the frame resolved for the pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampledMatch {
    /// Every mapped binding lends exactly the texture and subresources the frame resolved for its
    /// read, so the draw records as it is.
    Current,
    /// A mapped binding lends another texture, other subresources or another view dimension than
    /// the frame resolved for its read: the draw was prepared for another backing or range.
    Stale,
}

impl PassTarget {
    /// Compares `draw` with what the pass samples in the frame `context` prepares. `binds` maps
    /// each semantic the draw samples a declared target through to the layer the pass reads of it,
    /// as the read was declared ([`ResourceRef::new`] or [`TargetDeclaration::layer`]).
    ///
    /// # Errors
    /// [`FrameError::MissingPass`] when the frame has no such entry, and
    /// [`FrameError::FeaturePreparation`] naming `program` and the entry when the draw cannot be
    /// matched at all: a mapped layer the pass does not read, a mapped semantic no import of the
    /// draw lends a texture for, or an unmapped binding that lends a texture the pass reads.
    ///
    /// [`TargetDeclaration::layer`]: super::TargetDeclaration::layer
    pub fn sampled_match(
        &self,
        program: &'static str,
        draw: &PreparedProgramDraw,
        context: &PrepareContext<'_>,
        binds: &[(EngineSemantic, ResourceRef)],
    ) -> Result<SampledMatch, FrameError> {
        let reads = context.sampled_reads(self.entry())?;
        let mut current = true;
        for (index, (semantic, _)) in binds.iter().enumerate() {
            if binds[..index].iter().any(|(seen, _)| seen == semantic) {
                continue;
            }
            let mapped: Vec<_> = binds
                .iter()
                .filter(|(candidate, _)| candidate == semantic)
                .map(|(_, layer)| *layer)
                .collect();
            let Some(cells) = mapped_cells(reads, &mapped) else {
                let why = format!("binding {semantic} names a layer the pass does not read");
                return Err(refusal(program, self.entry(), &why));
            };
            let lent = draw.imported_texture(semantic).ok_or_else(|| {
                let why = format!("no import of the draw lends a texture for binding {semantic}");
                refusal(program, self.entry(), &why)
            })?;
            current &= lends_exactly(lent, &cells);
        }
        self.refuse_unmapped(program, draw, reads, binds)?;
        Ok(if current {
            SampledMatch::Current
        } else {
            SampledMatch::Stale
        })
    }

    /// Refuses `draw` unless it samples exactly what the frame resolved for the pass, as
    /// [`Self::sampled_match`] compares them. Call it on a draw just prepared from this frame's
    /// targets, and on a kept draw that a feature records without preparing it again.
    ///
    /// # Errors
    /// Those of [`Self::sampled_match`], and [`FrameError::FeaturePreparation`] naming `program`
    /// and the entry for a [`SampledMatch::Stale`] draw.
    pub fn admit_reads(
        &self,
        program: &'static str,
        draw: &PreparedProgramDraw,
        context: &PrepareContext<'_>,
        binds: &[(EngineSemantic, ResourceRef)],
    ) -> Result<(), FrameError> {
        match self.sampled_match(program, draw, context, binds)? {
            SampledMatch::Current => Ok(()),
            SampledMatch::Stale => Err(refusal(
                program,
                self.entry(),
                "its draw samples another texture or range than the frame resolved for the \
                 pass's reads",
            )),
        }
    }

    fn refuse_unmapped(
        &self,
        program: &'static str,
        draw: &PreparedProgramDraw,
        reads: &[SampledRead],
        binds: &[(EngineSemantic, ResourceRef)],
    ) -> Result<(), FrameError> {
        let unmapped = draw
            .imported_textures()
            .filter(|(semantic, _)| binds.iter().all(|(mapped, _)| mapped != *semantic))
            .find(|(_, lent)| reads.iter().any(|read| read.texture() == &lent.texture));
        match unmapped {
            Some((semantic, _)) => Err(refusal(
                program,
                self.entry(),
                &format!(
                    "binding {semantic} lends a texture the pass reads without naming the read"
                ),
            )),
            None => Ok(()),
        }
    }
}

fn same_layer(read: ResourceRef, layer: ResourceRef) -> bool {
    read.name == layer.name && read.layer == layer.layer
}

pub(super) fn mapped_cells<'a>(
    reads: &'a [SampledRead],
    mapped: &[ResourceRef],
) -> Option<Vec<&'a SampledRead>> {
    let cells: Vec<_> = reads
        .iter()
        .filter(|read| {
            mapped
                .iter()
                .any(|layer| same_layer(read.resource(), *layer))
        })
        .collect();
    (!cells.is_empty()
        && mapped
            .iter()
            .all(|layer| reads.iter().any(|read| same_layer(read.resource(), *layer))))
    .then_some(cells)
}

/// Whether `lent` covers exactly the mips and layers represented by `cells`.
pub(super) fn lends_exactly(lent: &ImportedTexture, cells: &[&SampledRead]) -> bool {
    let Some(first) = cells.first() else {
        return false;
    };
    let (min_mip, max_mip, min_layer, max_layer) = cells.iter().fold(
        (u32::MAX, 0, u32::MAX, 0),
        |(min_mip, max_mip, min_layer, max_layer), cell| {
            let resource = cell.resource();
            (
                min_mip.min(resource.mip),
                max_mip.max(resource.mip),
                min_layer.min(resource.layer),
                max_layer.max(resource.layer),
            )
        },
    );
    let layer_count = max_layer - min_layer + 1;
    let range = &lent.range;
    let expected_mips = min_mip..max_mip.saturating_add(1);
    let expected_layers = min_layer..max_layer.saturating_add(1);
    cells.iter().all(|cell| cell.texture() == &lent.texture)
        && range.mips == expected_mips
        && range.layers == expected_layers
        && covers_every_cell(cells, range.mips.clone(), range.layers.clone())
        && range.aspect == wgpu::TextureAspect::All
        && if layer_count == 1 {
            lent.dimension == wgpu::TextureViewDimension::D2
        } else {
            lent.dimension == wgpu::TextureViewDimension::D2Array
        }
        && first.texture() == &lent.texture
}

fn covers_every_cell(
    cells: &[&SampledRead],
    mips: std::ops::Range<u32>,
    layers: std::ops::Range<u32>,
) -> bool {
    let coordinates: Vec<_> = cells
        .iter()
        .map(|cell| (cell.resource().mip, cell.resource().layer))
        .collect();
    covers_grid(&coordinates, mips, layers)
}

fn covers_grid(
    cells: &[(u32, u32)],
    mips: std::ops::Range<u32>,
    layers: std::ops::Range<u32>,
) -> bool {
    let count = (mips.end - mips.start).checked_mul(layers.end - layers.start);
    count.is_some_and(|count| {
        usize::try_from(count).ok() == Some(cells.len())
            && mips.clone().all(|mip| {
                layers
                    .clone()
                    .all(|layer| cells.iter().filter(|cell| **cell == (mip, layer)).count() == 1)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::covers_grid;

    #[test]
    fn sampled_range_requires_each_mip_layer_pair() {
        assert!(!covers_grid(&[(0, 0), (1, 1)], 0..2, 0..2));
        assert!(!covers_grid(&[(0, 0), (2, 0)], 0..3, 0..1));
        assert!(covers_grid(&[(0, 0), (0, 1)], 0..1, 0..2));
    }
}
