//! Storage lent to one mapping pass and returned after the build consumes its input.

use std::collections::HashSet;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, RendererId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::CameraProbe;
use worldrunner_render_program::unity::offscreen::frame::{
    ListDraw, OffscreenFrame, Record, UndeclaredTextures,
};

use super::{Available, DefaultTexture, Placed};

#[derive(Default)]
pub(in crate::offscreen) struct FrameStorage {
    frame: Option<OffscreenFrame>,
    placements: Vec<Placed>,
    // Clear would release every B-tree node. Track writes in this pass and remove any unwritten
    // entries before handing the frame to the builder. Previous values never supply a mapping.
    pub(super) materials_written: HashSet<MaterialId>,
    pub(super) renderers_written: HashSet<RendererId>,
    pub(super) slots: Vec<Vec<MaterialId>>,
    pub(in crate::offscreen) draws: Vec<Vec<ListDraw>>,
}

impl FrameStorage {
    pub(super) fn begin(&mut self, available: &Available) -> (OffscreenFrame, Vec<Placed>) {
        self.materials_written.clear();
        self.renderers_written.clear();
        let mut frame = self.frame.take().unwrap_or_default();
        frame.blit_mesh = None;
        frame.blit_values = PropertyLayer::default();
        frame.globals = PropertyLayer::default();
        frame.global_keywords.clear();
        frame.render_textures.clear();
        frame.cameras.clear();
        frame.later_reads.clear();
        frame.probe = CameraProbe::default();
        frame.taps.clear();
        frame.undeclared_textures = UndeclaredTextures {
            // A texture nothing sets and the shader does not declare reads the grey default,
            // command-buffer records included: a 2D one for a 2D slot, a cube for a cube slot
            // and a 3D one for a 3D slot.
            d2: available
                .default_textures
                .contains(&DefaultTexture::Grey)
                .then(|| DefaultTexture::Grey.id()),
            cube: available
                .default_textures
                .contains(&DefaultTexture::GreyCube)
                .then(|| DefaultTexture::GreyCube.id()),
            d3: available
                .default_textures
                .contains(&DefaultTexture::Grey3d)
                .then(|| DefaultTexture::Grey3d.id()),
        };
        (frame, std::mem::take(&mut self.placements))
    }

    pub(super) fn discard_unwritten(&self, frame: &mut OffscreenFrame) {
        frame
            .materials
            .retain(|id, _| self.materials_written.contains(id));
        frame
            .renderers
            .retain(|id, _| self.renderers_written.contains(id));
    }

    pub(in crate::offscreen) fn recycle(
        &mut self,
        mut frame: OffscreenFrame,
        mut placements: Vec<Placed>,
    ) {
        for renderer in frame.renderers.values_mut().rev() {
            let mut slots = std::mem::take(&mut renderer.materials);
            if slots.capacity() > 0 {
                slots.clear();
                self.slots.push(slots);
            }
        }
        for record in frame.records.drain(..).rev() {
            if let Record::Draws(list) = record
                && let Some(list) = Arc::into_inner(list)
            {
                let mut draws = list.draws;
                draws.clear();
                self.draws.push(draws);
            }
        }
        placements.clear();
        self.placements = placements;
        self.frame = Some(frame);
    }
}
