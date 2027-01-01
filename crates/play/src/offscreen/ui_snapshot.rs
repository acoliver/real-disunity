//! Freeze the mutable bindings of a drained camera list using ordered GPU copies.

use std::collections::BTreeMap;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record, RenderTextureSpec};

use super::frame::{Mapper, render_dimension, texture_spec};
use super::ids;

impl Mapper<'_> {
    pub(super) fn freeze_ui_globals(&mut self, next_texture: &mut u64) -> GlobalState {
        let mut state = self.global_state().as_ref().clone();
        let mut copied = BTreeMap::new();
        state.revision = self.storage.next_revision();
        for input in state.values.textures.values_mut() {
            if let Some(target) = *copied
                .entry(input.texture)
                .or_insert_with(|| self.freeze_ui_texture(input.texture, next_texture))
            {
                input.texture = target;
            }
        }
        state
    }

    fn freeze_ui_texture(
        &mut self,
        source: TextureId,
        next_texture: &mut u64,
    ) -> Option<TextureId> {
        let desc = self.described(source)?;
        let dimension = render_dimension(desc);
        // Volumes are compute-only and cannot be sampled by a draw in this graph.
        if dimension.is_volume() {
            return None;
        }
        let target = ids::ui_snapshot(*next_texture);
        *next_texture += 1;
        let spec = RenderTextureSpec {
            depth_bits: if desc.format == 0 {
                u8::try_from(desc.depth_bits).unwrap_or(u8::MAX)
            } else {
                0
            },
            depth_stencil_format: if desc.format == 0 {
                desc.depth_stencil_format
            } else {
                0
            },
            generation: 0,
            ..texture_spec(target, desc)
        };
        let copies = copy_subresources(source, &spec);
        self.frame.render_textures.push(spec);
        self.with_auto_mips(super::record_set::RecordSet::Many(copies), None, false);
        Some(target)
    }
}

fn copy_subresources(source: TextureId, spec: &RenderTextureSpec) -> Vec<Record> {
    let target = spec.id;
    (0..spec.layers())
        .flat_map(|element| {
            (0..spec.mips).map(move |mip| Record::CopyTexture {
                source,
                source_element: element,
                source_mip: mip,
                target,
                target_element: element,
                target_mip: mip,
            })
        })
        .collect()
}

pub(super) fn is_snapshot_copy(record: &Record) -> bool {
    matches!(record, Record::CopyTexture { target, .. } if ids::is_ui_snapshot(*target))
}
