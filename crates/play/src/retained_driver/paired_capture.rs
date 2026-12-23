//! Read the original game screen only after the viewer has joined its display capture.

use super::{DisplayCaptureEvidence, WindowlessDiagnostic, play_player_windowless_inner};
use crate::{Capture, PlayError, PlayerWindow, PreparedPlayer};

/// Game screen and final display samples from the same retained submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedCaptureEvidence {
    /// Screen texels in `display.points` order, with sRGB colour and unmodified alpha.
    pub terminal_rgba8_srgb: [[u8; 4]; 2],
    /// Final RGB samples, top-left coordinates and the original capture receipt.
    pub display: DisplayCaptureEvidence,
}

/// Samples the game screen before the viewer draws UI and the completed display after it.
/// `frame` must be a requested game frame. Give two distinct `[x, y]` pixels from the top left,
/// suspect then control. This consumes the staged screen image on the player's device.
///
/// # Errors
/// Returns the normal windowless capture errors and refuses an incomplete submission, an
/// incompatible screen, invalid points or a failed readback.
pub fn play_player_windowless_paired_diagnostic(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    frame: u64,
    points: [[u32; 2]; 2],
) -> Result<(Vec<Capture>, PairedCaptureEvidence), PlayError> {
    let mut run = play_player_windowless_inner(
        prepared,
        window,
        Some(frame),
        Some(WindowlessDiagnostic::Paired(points)),
    )?;
    let (terminal, display) = run.take_display(frame)?;
    let device = run.paired_device.ok_or_else(|| {
        PlayError::Invalid(format!(
            "missing device for paired capture of frame {frame}"
        ))
    })?;
    let read = TerminalRead {
        frame: terminal.frame,
        complete: terminal.ticket.is_complete(),
        extent: terminal.image.size(),
        format: terminal.image.format(),
    };
    let paired = read.pair(display, || {
        terminal.image.resolve(&device).map_err(|error| {
            PlayError::Invalid(format!(
                "terminal readback of frame {frame} failed: {error}"
            ))
        })
    })?;
    Ok((run.captures, paired))
}

struct TerminalRead {
    frame: u64,
    complete: bool,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
}

impl TerminalRead {
    fn pair(
        self,
        display: DisplayCaptureEvidence,
        resolve: impl FnOnce() -> Result<Vec<u8>, PlayError>,
    ) -> Result<PairedCaptureEvidence, PlayError> {
        let receipt = &display.display_composite_receipt;
        let invalid =
            |reason: &str| PlayError::Invalid(format!("terminal frame {}: {reason}", self.frame));
        if self.frame != receipt.submitted.play_frame || !self.complete {
            return Err(invalid(
                "the selected submission has not completed for this frame",
            ));
        }
        if self.extent != receipt.delivered.extent || self.extent.contains(&0) {
            return Err(invalid(
                "screen and display extents must match and be nonzero",
            ));
        }
        if self.format != wgpu::TextureFormat::Rgba8UnormSrgb {
            return Err(invalid("expected an sRGB RGBA8 screen"));
        }
        let [width, height] = self.extent;
        let points = display.points;
        if points[0] == points[1] || points.iter().any(|&[x, y]| x >= width || y >= height) {
            return Err(invalid("expected two distinct points on the screen"));
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| invalid("screen byte count overflow"))?;
        let bytes = resolve()?;
        if bytes.len() != len {
            return Err(invalid(
                "readback does not contain exactly the packed screen rows",
            ));
        }
        // The staged screen starts at the bottom. Bounds and packed length were checked above.
        let terminal_rgba8_srgb = points.map(|[x, y]| {
            let row = (height - 1 - y) as usize;
            let offset = (row * width as usize + x as usize) * 4;
            std::array::from_fn(|channel| bytes[offset + channel])
        });
        Ok(PairedCaptureEvidence {
            terminal_rgba8_srgb,
            display,
        })
    }
}

#[cfg(test)]
#[path = "paired_tests.rs"]
mod tests;
