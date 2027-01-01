//! The position and output buffers of a layered page count in the cache authority's census.
use super::*;
use crate::device::GpuContext;
use crate::frame_hold::{owned, while_in_flight};
use crate::terrain::pages::{
    residency_tests::{context, settings},
    scene::{ScenePages, TerrainPageSource},
};
use worldrunner_render_gpu::{census::MemoryRefusal, configuration::AllocationBudget};
use worldrunner_render_plan::*;
use worldrunner_render_post::FrameError;

const INPUTS: &str = "layered terrain input";
/// A 40 by 24 page: eight bytes a position after an eight byte header, and sixteen an output.
const POSITION_BYTES: u64 = 40 * 24 * 8 + 8;
const INPUT_BYTES: u64 = POSITION_BYTES + 40 * 24 * 16;

fn source() -> LayeredGpuSource {
    let (terrain, resources) = super::tests::fixture(
        TerrainSplatFilter::Bilinear,
        TerrainColorizationChannels::Rgb,
    );
    LayeredGpuSource::new(&terrain, &resources).unwrap()
}

fn page_settings() -> TerrainPageSettings {
    let mut parts = settings().parts();
    parts.interior = [32, 16];
    parts.border = 4;
    parts.maximum_selected_pages = 1;
    parts.maximum_depth = 0;
    parts.upload_bytes_per_frame = 100_000;
    let wide = TerrainPageSettings::new(parts).unwrap();
    // One page an upload frame, so a capture keeps one scratch.
    parts.upload_bytes_per_frame = wide.page_bytes() / 2 * 3;
    TerrainPageSettings::new(parts).unwrap()
}

/// Records the composition of the root page into a new frame and ends the frame with `end`.
fn compose_root(
    context: &GpuContext,
    source: &LayeredGpuSource,
    cache: &ResidentPages,
    end: impl FnOnce(worldrunner_render_gpu::submission::RecordingFrame),
) -> Result<(), PageEncodeError> {
    let authority = context.submission();
    let mut frame = authority.begin(context.device()).unwrap();
    let pending = cache.reserve(&frame, PageKey::ROOT).unwrap();
    let encoded = source.encode_page(
        context.device(),
        &mut frame,
        &PageWriter::new_layered(context.device(), cache.settings()),
        cache,
        pending,
    );
    end(frame);
    encoded
}

fn cache(context: &GpuContext, source: &LayeredGpuSource) -> ResidentPages {
    ResidentPages::new_layered(
        context.device(),
        context.submission(),
        page_settings(),
        1,
        AllocationBudget(1_000_000),
        source,
    )
    .unwrap()
}

#[test]
fn layered_page_inputs_are_counted_until_their_frame_completes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = source();
    let cache = cache(&context, &source);
    let census = context.submission().census().clone();
    let mut recorded = 0;
    compose_root(&context, &source, &cache, |frame| {
        recorded = owned(&census, INPUTS);
        frame.finish().submit().unwrap().index().unwrap();
    })
    .unwrap();
    let in_flight = while_in_flight(&context, || owned(&census, INPUTS));
    assert_eq!(
        [recorded, in_flight, owned(&census, INPUTS)],
        [INPUT_BYTES, INPUT_BYTES, 0],
        "recorded, in flight, complete"
    );
}

#[test]
fn layered_page_inputs_without_room_are_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = source();
    let cache = cache(&context, &source);
    source
        .resident(context.device(), context.submission())
        .unwrap();
    let census = context.submission().census().clone();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = compose_root(&context, &source, &cache, |frame| frame.finish().cancel());
    assert!(
        matches!(
            &refused,
            Err(PageEncodeError::Layered(LayeredGpuError::Memory(MemoryRefusal {
                owner,
                bytes: POSITION_BYTES,
                ..
            }))) if owner == INPUTS
        ),
        "{refused:?}"
    );
}

fn scene_pages(context: &GpuContext, source: LayeredGpuSource) -> ScenePages {
    let pages = TerrainPageSource {
        settings: page_settings(),
        slots: 1,
        budget: AllocationBudget(1_000_000),
        sample: Box::new(|_| unreachable!("layered pages compose on the GPU")),
    };
    ScenePages::with_layered(
        context.device(),
        context.submission(),
        pages,
        [0.0, 0.0, 4.0, 4.0],
        Some(std::sync::Arc::new(source)),
    )
    .unwrap()
}

#[test]
fn capture_scratch_is_counted_while_the_capture_or_a_frame_holds_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let mut pages = scene_pages(&context, source());
    pages.prepare_capture(context.device()).unwrap();
    let prepared = owned(&census, INPUTS);
    let mut frame = context.submission().begin(context.device()).unwrap();
    pages
        .prepare(context.device(), &mut frame, glam::Mat4::IDENTITY, [32, 32])
        .unwrap();
    frame.finish().submit().unwrap().index().unwrap();
    let cleared = while_in_flight(&context, || {
        pages.clear_capture();
        owned(&census, INPUTS)
    });
    assert_eq!(
        [prepared, cleared, owned(&census, INPUTS)],
        [INPUT_BYTES, INPUT_BYTES, 0],
        "prepared, cleared with its frame in flight, complete"
    );
}

#[test]
fn capture_scratch_without_room_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = source();
    source
        .resident(context.device(), context.submission())
        .unwrap();
    let mut pages = scene_pages(&context, source);
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = pages.prepare_capture(context.device());
    assert!(
        matches!(
            &refused,
            Err(FrameError::Memory(MemoryRefusal { owner, bytes: POSITION_BYTES, .. }))
                if owner == INPUTS
        ),
        "{refused:?}"
    );
}
