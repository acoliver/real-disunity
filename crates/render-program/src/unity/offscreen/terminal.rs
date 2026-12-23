//! The reserved readback that freezes a frame's native screen writer path.

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::RasterId;

use crate::ids::TextureId;

use super::error::OffscreenError;
use super::operations::OffscreenOperations;
use super::readback::{ReadSource, readback_operation};

pub(super) const TERMINAL_READBACK_ID: RasterId =
    RasterId::new(StageId::new("offscreen terminal readback", 0), 0);

impl OffscreenOperations {
    pub(super) fn freeze_terminal(&mut self, screen: TextureId) -> Result<(), OffscreenError> {
        let imported = self
            .tracker
            .imported(screen)
            .ok_or(OffscreenError::UnknownTexture(screen))?;
        let color = imported
            .color
            .ok_or(OffscreenError::NoColorAttachment(screen))?;
        let native = self
            .tracker
            .primary_texture(screen)
            .ok_or(OffscreenError::NoColorAttachment(screen))?;
        let format = native.format();
        if format.block_dimensions() != (1, 1)
            || format
                .block_copy_size(Some(wgpu::TextureAspect::All))
                .is_none()
            || native.sample_count() != 1
            || !native.usage().contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(OffscreenError::Refused(
                "terminal screen must be a copyable, uncompressed, single-sample color texture"
                    .to_owned(),
            ));
        }
        let screen_view = self.tracker.cell_view(
            color,
            (0, 0),
            wgpu::TextureAspect::All,
            self.tracker.cell(color, 0, 0),
        )?;
        let source = ReadSource {
            texture: screen,
            key: color,
            format,
            size: [native.width(), native.height()],
            aspect: wgpu::TextureAspect::All,
            mip: 0,
            layer: 0,
        };
        let (copy, image) = readback_operation(
            &self.device,
            self.authority.census(),
            &mut self.tracker,
            &source,
            TERMINAL_READBACK_ID,
        )?;
        let terminal =
            crate::offscreen::TerminalCheck::freeze(screen_view, &self.operations, &copy)
                .map_err(OffscreenError::Refused)?;
        self.operations.push(copy);
        self.terminal = Some(Box::new(terminal));
        self.terminal_image = Some(image);
        Ok(())
    }
}
