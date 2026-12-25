use super::super::super::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::renderer) enum Refusal {
    WrongRenderExtent,
    UnsupportedFormat,
    WrongDimension,
    WrongLayerCount,
    WrongMipCount,
    WrongSampleCount,
    WrongUsage,
    CaptureRouteMismatch,
    WrongRouteFormat,
    WrongBacking,
    SurfaceFrame,
    MissingDisplay,
    NativeProducts,
    TermProducts,
    CompletedProducts,
    MappingPending,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Offscreen,
    Surface,
}

#[derive(Clone, Copy)]
pub(super) struct TextureFacts {
    pub viewport: Viewport,
    pub render_extent: Viewport,
    pub format: wgpu::TextureFormat,
    pub pinned_format: wgpu::TextureFormat,
    pub dimension: wgpu::TextureDimension,
    pub layers: u32,
    pub mips: u32,
    pub samples: u32,
    pub usage: wgpu::TextureUsages,
    pub capture_matches: bool,
    pub execution_backing_matches: bool,
    pub destination: Destination,
    pub view_backing_matches: bool,
}

pub(super) fn validate(facts: TextureFacts) -> Result<(), Refusal> {
    if facts.viewport != facts.render_extent {
        return Err(Refusal::WrongRenderExtent);
    }
    if !matches!(
        facts.format,
        wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
    ) {
        return Err(Refusal::UnsupportedFormat);
    }
    if facts.format != facts.pinned_format {
        return Err(Refusal::WrongRouteFormat);
    }
    if facts.dimension != wgpu::TextureDimension::D2 {
        return Err(Refusal::WrongDimension);
    }
    if facts.layers != 1 {
        return Err(Refusal::WrongLayerCount);
    }
    if facts.mips != 1 {
        return Err(Refusal::WrongMipCount);
    }
    if facts.samples != 1 {
        return Err(Refusal::WrongSampleCount);
    }
    let required = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC;
    if facts.usage != required {
        return Err(Refusal::WrongUsage);
    }
    if !facts.capture_matches {
        return Err(Refusal::CaptureRouteMismatch);
    }
    if facts.destination == Destination::Surface {
        return Err(Refusal::SurfaceFrame);
    }
    if !facts.execution_backing_matches || !facts.view_backing_matches {
        return Err(Refusal::WrongBacking);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct ProductState {
    pub display: bool,
    pub native_count: usize,
    pub term_count: usize,
    pub completed: bool,
    pub mapping_pending: bool,
}

pub(super) fn validate_state(state: ProductState) -> Result<(), Refusal> {
    if !state.display {
        return Err(Refusal::MissingDisplay);
    }
    if state.native_count != 0 {
        return Err(Refusal::NativeProducts);
    }
    if state.term_count != 0 {
        return Err(Refusal::TermProducts);
    }
    if state.completed {
        return Err(Refusal::CompletedProducts);
    }
    if state.mapping_pending {
        return Err(Refusal::MappingPending);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Destination, ProductState, Refusal, TextureFacts, validate, validate_state};
    use crate::renderer::Viewport;

    const EXPECTED: Viewport = Viewport {
        width: 640,
        height: 360,
    };
    const USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
        .union(wgpu::TextureUsages::TEXTURE_BINDING)
        .union(wgpu::TextureUsages::COPY_SRC);

    fn valid_texture() -> TextureFacts {
        TextureFacts {
            viewport: EXPECTED,
            render_extent: EXPECTED,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            pinned_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            dimension: wgpu::TextureDimension::D2,
            layers: 1,
            mips: 1,
            samples: 1,
            usage: USAGE,
            capture_matches: true,
            execution_backing_matches: true,
            destination: Destination::Offscreen,
            view_backing_matches: true,
        }
    }

    #[test]
    fn recycled_unmapped_display_needs_no_fresh_backing_marker() {
        assert_eq!(validate(valid_texture()), Ok(()));
        assert_eq!(validate_state(eligible_state()), Ok(()));
    }

    /// Extent, format, dimension, layer and mip cases of the original display texture roster.
    fn original_display_extent_and_shape_cases()
    -> Vec<(&'static str, TextureFacts, Option<Refusal>)> {
        vec![
            (
                "ordinary backing must match the active render extent independently",
                TextureFacts {
                    render_extent: Viewport {
                        width: 320,
                        height: 180,
                    },
                    ..valid_texture()
                },
                Some(Refusal::WrongRenderExtent),
            ),
            ("pinned RGBA8 sRGB texture", valid_texture(), None),
            (
                "ordinary backing dimensions must match its active output extent",
                TextureFacts {
                    viewport: Viewport {
                        width: 800,
                        height: 600,
                    },
                    ..valid_texture()
                },
                Some(Refusal::WrongRenderExtent),
            ),
            (
                "linear RGBA8 rejected",
                TextureFacts {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    ..valid_texture()
                },
                Some(Refusal::UnsupportedFormat),
            ),
            (
                "2D texture required",
                TextureFacts {
                    dimension: wgpu::TextureDimension::D3,
                    ..valid_texture()
                },
                Some(Refusal::WrongDimension),
            ),
            (
                "single layer required",
                TextureFacts {
                    layers: 2,
                    ..valid_texture()
                },
                Some(Refusal::WrongLayerCount),
            ),
            (
                "single mip required",
                TextureFacts {
                    mips: 2,
                    ..valid_texture()
                },
                Some(Refusal::WrongMipCount),
            ),
        ]
    }

    /// Sample count, usage and route cases of the original display texture roster.
    fn original_display_sampling_and_route_cases()
    -> Vec<(&'static str, TextureFacts, Option<Refusal>)> {
        vec![
            (
                "single sample required",
                TextureFacts {
                    samples: 4,
                    ..valid_texture()
                },
                Some(Refusal::WrongSampleCount),
            ),
            (
                "exact original usage required",
                TextureFacts {
                    usage: USAGE | wgpu::TextureUsages::COPY_DST,
                    ..valid_texture()
                },
                Some(Refusal::WrongUsage),
            ),
            (
                "missing copy source usage",
                TextureFacts {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    ..valid_texture()
                },
                Some(Refusal::WrongUsage),
            ),
            (
                "selected display capture must match route",
                TextureFacts {
                    capture_matches: false,
                    ..valid_texture()
                },
                Some(Refusal::CaptureRouteMismatch),
            ),
            (
                "allowed but swapped sRGB format rejected",
                TextureFacts {
                    format: wgpu::TextureFormat::Bgra8UnormSrgb,
                    ..valid_texture()
                },
                Some(Refusal::WrongRouteFormat),
            ),
        ]
    }

    /// Backing and surface cases of the original display texture roster.
    fn original_display_backing_cases() -> Vec<(&'static str, TextureFacts, Option<Refusal>)> {
        vec![
            (
                "API projection: alternate equal-descriptor backing rejected",
                TextureFacts {
                    execution_backing_matches: false,
                    ..valid_texture()
                },
                Some(Refusal::WrongBacking),
            ),
            (
                "API projection: output view belongs to another texture",
                TextureFacts {
                    view_backing_matches: false,
                    ..valid_texture()
                },
                Some(Refusal::WrongBacking),
            ),
            (
                "API projection: surface frame rejected",
                TextureFacts {
                    destination: Destination::Surface,
                    ..valid_texture()
                },
                Some(Refusal::SurfaceFrame),
            ),
        ]
    }

    #[test]
    fn original_display_texture_roster() {
        let cases = original_display_extent_and_shape_cases()
            .into_iter()
            .chain(original_display_sampling_and_route_cases())
            .chain(original_display_backing_cases());
        for (name, facts, expected_refusal) in cases {
            assert_eq!(
                validate(facts),
                expected_refusal.map_or(Ok(()), Err),
                "{name}"
            );
        }
    }

    #[test]
    fn original_display_product_state_roster() {
        let cases = [
            ("one unmapped display only", eligible_state(), None),
            (
                "missing display",
                ProductState {
                    display: false,
                    ..eligible_state()
                },
                Some(Refusal::MissingDisplay),
            ),
            (
                "native products rejected",
                ProductState {
                    native_count: 1,
                    ..eligible_state()
                },
                Some(Refusal::NativeProducts),
            ),
            (
                "term products rejected",
                ProductState {
                    term_count: 1,
                    ..eligible_state()
                },
                Some(Refusal::TermProducts),
            ),
            (
                "completed output rejected",
                ProductState {
                    completed: true,
                    ..eligible_state()
                },
                Some(Refusal::CompletedProducts),
            ),
            (
                "in-progress display map rejected",
                ProductState {
                    mapping_pending: true,
                    ..eligible_state()
                },
                Some(Refusal::MappingPending),
            ),
        ];

        for (name, state, expected_refusal) in cases {
            assert_eq!(
                validate_state(state),
                expected_refusal.map_or(Ok(()), Err),
                "{name}"
            );
        }
    }

    fn eligible_state() -> ProductState {
        ProductState {
            display: true,
            native_count: 0,
            term_count: 0,
            completed: false,
            mapping_pending: false,
        }
    }
}
