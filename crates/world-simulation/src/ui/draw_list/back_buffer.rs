use super::super::presentation::UiBlur;
use super::{
    UiBackBuffer, UiDrawKind, UiDrawList, UiError, UiImage, UiNineSlice, UiRect, check_color,
};

impl UiDrawList<'_> {
    /// Samples the already-composited display at this position in painter order.
    pub fn back_buffer_rect(
        &mut self,
        destination: UiRect,
        mask: Option<UiImage>,
        style: UiBackBuffer,
    ) -> Result<(), UiError> {
        destination.validate()?;
        style.source.validate()?;
        if destination.empty() || style.source.empty() {
            return Err(UiError::InvalidRect);
        }
        let blur = UiBlur {
            radius_px: style.radius_px,
            scale: style.scale,
        };
        blur.validate()?;
        match mask {
            Some(image) => self.masked_back_buffer(image, destination, style, blur),
            None => self.plain_back_buffer(destination, style, blur),
        }
    }

    fn masked_back_buffer(
        &mut self,
        image: UiImage,
        destination: UiRect,
        style: UiBackBuffer,
        blur: UiBlur,
    ) -> Result<(), UiError> {
        let first = self.presentation.draws.len();
        self.nine_slice(
            image,
            destination,
            UiNineSlice {
                source: Some(style.source),
                insets: style.insets,
                scale: style.scale,
                color: style.tint,
                desaturation: style.desaturation,
                gamma: style.gamma,
                ..UiNineSlice::default()
            },
        )?;
        let order = self.order.first_hierarchy + first;
        for (i, draw) in self.presentation.draws[first..].iter_mut().enumerate() {
            // A stable painter sort must not interleave another draw among these slices.
            draw.hierarchy_order = order;
            draw.kind = if i == 0 {
                UiDrawKind::BackBuffer(blur)
            } else {
                UiDrawKind::BackBufferSlice
            };
        }
        Ok(())
    }

    fn plain_back_buffer(
        &mut self,
        destination: UiRect,
        style: UiBackBuffer,
        blur: UiBlur,
    ) -> Result<(), UiError> {
        check_color(style.tint)?;
        if !(0. ..=1.).contains(&style.desaturation) {
            return Err(UiError::InvalidDesaturation);
        }
        if !style.gamma.is_finite() || style.gamma <= 0. {
            return Err(UiError::InvalidGamma);
        }
        if self.hidden(destination) {
            return Ok(());
        }
        let mut draw = self.quad(
            destination.points(),
            [0., 0., 1., 1.],
            style.tint,
            None,
            UiDrawKind::BackBuffer(blur),
        )?;
        draw.desaturation = style.desaturation;
        draw.gamma = style.gamma;
        self.commit(vec![draw])
    }
}
