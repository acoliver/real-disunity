use crate::{CaptureOutput, RetainedCaptureProducts, RetainedCaptureRecipe, ViewerError};
use worldrunner_render_scene::{
    Viewport,
    offscreen::{LinearRgbaImage, RgbaImage},
};

pub(super) struct Accumulation {
    size: Viewport,
    factor: u32,
    divisor: u64,
    linear_divisor: f64,
    display: Option<Vec<[u64; 4]>>,
    linear: Option<Vec<[f64; 4]>>,
}
impl Accumulation {
    pub fn new(size: Viewport, recipe: &RetainedCaptureRecipe) -> Self {
        // Admission bounds the raster, so the pixel count fits.
        let count = size.width as usize * size.height as usize;
        let factor = f64::from(recipe.supersample());
        Self {
            size,
            factor: recipe.supersample(),
            divisor: u64::from(recipe.supersample()).pow(2) * u64::from(recipe.temporal_samples()),
            linear_divisor: factor * factor * f64::from(recipe.temporal_samples()),
            display: recipe
                .outputs()
                .contains(&CaptureOutput::Srgb8)
                .then(|| vec![[0; 4]; count]),
            linear: recipe
                .outputs()
                .contains(&CaptureOutput::LinearHdr)
                .then(|| vec![[0.0; 4]; count]),
        }
    }
    pub fn add(&mut self, products: &RetainedCaptureProducts) -> Result<(), ViewerError> {
        let width = self.size.width * self.factor;
        if let Some(image) = &products.srgb8 {
            assert_eq!(
                image.viewport,
                Viewport {
                    width,
                    height: self.size.height * self.factor
                }
            );
        }
        if let Some(image) = &products.linear_hdr {
            assert_eq!(
                image.viewport,
                Viewport {
                    width,
                    height: self.size.height * self.factor
                }
            );
        }
        let mut display = requested(self.display.as_deref_mut(), products.srgb8.as_ref())?;
        let mut linear = requested(self.linear.as_deref_mut(), products.linear_hdr.as_ref())?;
        for_each_sample(self.size, self.factor, |output, input| {
            if let Some((sum, image)) = &mut display {
                for (channel, value) in sum[output].iter_mut().enumerate() {
                    *value += u64::from(image.pixels[input * 4 + channel]);
                }
            }
            if let Some((sum, image)) = &mut linear {
                for (channel, value) in sum[output].iter_mut().enumerate() {
                    *value += f64::from(image.pixels[input][channel]);
                }
            }
        });
        Ok(())
    }
    pub fn finish(self) -> Result<RetainedCaptureProducts, ViewerError> {
        let srgb8 = self
            .display
            .map(|pixels| average_bytes(pixels, self.divisor))
            .transpose()?
            .map(|pixels| RgbaImage {
                viewport: self.size,
                pixels,
            });
        Ok(RetainedCaptureProducts {
            srgb8,
            linear_hdr: self.linear.map(|pixels| LinearRgbaImage {
                viewport: self.size,
                pixels: pixels
                    .into_iter()
                    .map(|pixel| {
                        (glam::DVec4::from_array(pixel) / self.linear_divisor)
                            .as_vec4()
                            .to_array()
                    })
                    .collect(),
            }),
            ..Default::default()
        })
    }
}

/// Pairs a requested sum with the image that feeds it.
fn requested<'a, S, I>(
    sum: Option<&'a mut [S]>,
    image: Option<&'a I>,
) -> Result<Option<(&'a mut [S], &'a I)>, ViewerError> {
    match (sum, image) {
        (Some(sum), Some(image)) => Ok(Some((sum, image))),
        (Some(_), None) => Err(ViewerError::Driver(
            "accumulated capture sample lacks a requested image".into(),
        )),
        (None, _) => Ok(None),
    }
}

/// Visits every supersample with its output pixel index and its input pixel index.
fn for_each_sample(size: Viewport, factor: u32, mut visit: impl FnMut(usize, usize)) {
    let width = size.width * factor;
    for y in 0..size.height {
        for x in 0..size.width {
            let output = (y * size.width + x) as usize;
            for dy in 0..factor {
                for dx in 0..factor {
                    let input = ((y * factor + dy) * width + x * factor + dx) as usize;
                    visit(output, input);
                }
            }
        }
    }
}

fn average_bytes(pixels: Vec<[u64; 4]>, divisor: u64) -> Result<Vec<u8>, ViewerError> {
    pixels
        .into_iter()
        .flatten()
        .map(|value| {
            u8::try_from((value + divisor / 2) / divisor).map_err(|_| {
                ViewerError::Driver("accumulated capture average exceeds a byte".into())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_integer_box_filter_and_temporal_average() {
        let recipe = RetainedCaptureRecipe::new(
            2,
            2,
            crate::CaptureJitter::None,
            false,
            vec![CaptureOutput::Srgb8],
            10000,
        )
        .unwrap();
        let mut sum = Accumulation::new(
            Viewport {
                width: 1,
                height: 1,
            },
            &recipe,
        );
        for value in [0, 8] {
            sum.add(&RetainedCaptureProducts {
                srgb8: Some(RgbaImage {
                    viewport: Viewport {
                        width: 2,
                        height: 2,
                    },
                    pixels: vec![
                        value,
                        1,
                        2,
                        255,
                        value + 2,
                        3,
                        4,
                        255,
                        value + 4,
                        5,
                        6,
                        255,
                        value + 6,
                        7,
                        8,
                        255,
                    ],
                }),
                linear_hdr: None,
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(sum.finish().unwrap().srgb8.unwrap().pixels, [7, 4, 5, 255]);
    }
}
