use super::{
    UiDrawKind, UiDrawList, UiError, UiImageOptions, UiImageSource, UiRect, UiTexture, check_color,
    check_transform, rotate,
};

impl UiDrawList<'_> {
    pub fn image<'a>(
        &mut self,
        image: impl Into<UiImageSource<'a>>,
        destination: UiRect,
        options: UiImageOptions,
    ) -> Result<(), UiError> {
        destination.validate()?;
        let source = image.into();
        let source_rect = source.source(options.source)?;
        validate_image_options(options)?;
        if self.hidden(destination) {
            return Ok(());
        }
        self.check_count(1)?;
        let (uv, points) =
            image_geometry(source.size().as_vec2(), source_rect, destination, options);
        let (kind, texture, stream) = match source {
            UiImageSource::Static(image) => (
                UiDrawKind::Graphic,
                Some(UiTexture::Image(image.id.0)),
                None,
            ),
            UiImageSource::Stream(frame) => {
                if self
                    .presentation
                    .streams
                    .get(&frame.key().id)
                    .is_some_and(|held| held != frame)
                {
                    return Err(UiError::ConflictingStreamFrame);
                }
                (UiDrawKind::StreamImage(frame.key()), None, Some(frame))
            }
        };
        let mut draw = self.quad(points, uv, [1.; 4], texture, kind)?;
        draw.corner_colors = Some(options.colors);
        draw.desaturation = options.desaturation;
        draw.gamma = options.gamma;
        self.commit(vec![draw])?;
        if let Some(frame) = stream {
            self.presentation
                .streams
                .entry(frame.key().id)
                .or_insert_with(|| frame.clone());
        }
        Ok(())
    }
}

fn validate_image_options(options: UiImageOptions) -> Result<(), UiError> {
    if !(0.0..=1.0).contains(&options.desaturation) {
        return Err(UiError::InvalidDesaturation);
    }
    if !options.gamma.is_finite() || options.gamma <= 0.0 {
        return Err(UiError::InvalidGamma);
    }
    for color in options.colors {
        check_color(color)?;
    }
    check_transform(options.rotation_radians, options.pivot)
}

fn image_geometry(
    extent: glam::Vec2,
    source: UiRect,
    destination: UiRect,
    options: UiImageOptions,
) -> ([f32; 4], [glam::Vec2; 4]) {
    let (low, high) = (
        source.origin / extent,
        (source.origin + source.size) / extent,
    );
    let mut uv = [low.x, low.y, high.x, high.y];
    if options.flip.x() {
        uv.swap(0, 2);
    }
    if options.flip.y() {
        uv.swap(1, 3);
    }
    let points = rotate(
        destination.points(),
        destination,
        options.rotation_radians,
        options.pivot,
    );
    (uv, points)
}
