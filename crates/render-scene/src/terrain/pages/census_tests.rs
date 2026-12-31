//! Page upload and capture buffers count in the census of the cache's authority.
use super::{
    composition::{LayerSample, MaterialImage, MaterialTexel},
    mip_gpu::{PageEncodeError, PageWriter},
    residency::ResidentPages,
    residency_tests::{context, settings},
    scene::{ScenePages, TerrainPageSource},
    selection::PageKey,
};
use crate::device::GpuContext;
use crate::frame_hold::{owned, while_in_flight};
use worldrunner_render_gpu::{census::MemoryRefusal, configuration::AllocationBudget};
use worldrunner_render_post::FrameError;

const PACKED: &str = "terrain page packed input";
const CAPTURE: &str = "terrain page capture input";
/// Eight bytes for each of the 5 by 7 texels of a page of [`settings`].
const INPUT_BYTES: u64 = 5 * 7 * 8;

fn cache(context: &GpuContext) -> ResidentPages {
    ResidentPages::new(
        context.device(),
        context.submission(),
        settings(),
        2,
        AllocationBudget(100_000),
    )
    .unwrap()
}

fn image() -> MaterialImage {
    let texel = MaterialTexel {
        color: [127; 4],
        normal_roughness: [128, 128, 255, 100],
    };
    MaterialImage::new(settings().extent(), vec![texel; 35]).unwrap()
}

/// Records the upload of the root page into a new frame and ends the frame with `end`.
fn upload_root(
    context: &GpuContext,
    cache: &ResidentPages,
    end: impl FnOnce(worldrunner_render_gpu::submission::RecordingFrame),
) -> Result<(), PageEncodeError> {
    let authority = context.submission();
    let mut frame = authority.begin(context.device()).unwrap();
    let pending = cache.reserve(&frame, PageKey::ROOT).unwrap();
    let encoded = PageWriter::new(context.device(), settings()).encode(
        context.device(),
        &mut frame,
        cache,
        pending,
        &image(),
    );
    end(frame);
    encoded
}

#[test]
fn packed_page_input_is_counted_until_its_frame_completes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cache = cache(&context);
    let census = context.submission().census().clone();
    let mut recorded = 0;
    upload_root(&context, &cache, |frame| {
        recorded = owned(&census, PACKED);
        frame.finish().submit().unwrap().index().unwrap();
    })
    .unwrap();
    let in_flight = while_in_flight(&context, || owned(&census, PACKED));
    assert_eq!(
        [recorded, in_flight, owned(&census, PACKED)],
        [INPUT_BYTES, INPUT_BYTES, 0],
        "recorded, in flight, complete"
    );
}

#[test]
fn packed_page_input_of_a_cancelled_frame_is_released() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cache = cache(&context);
    let census = context.submission().census().clone();
    let mut recorded = 0;
    upload_root(&context, &cache, |frame| {
        recorded = owned(&census, PACKED);
        frame.finish().cancel();
    })
    .unwrap();
    assert_eq!([recorded, owned(&census, PACKED)], [INPUT_BYTES, 0]);
}

#[test]
fn packed_page_input_without_room_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cache = cache(&context);
    let census = context.submission().census().clone();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = upload_root(&context, &cache, |frame| frame.finish().cancel());
    assert!(
        matches!(
            &refused,
            Err(PageEncodeError::Memory(MemoryRefusal { owner, bytes: INPUT_BYTES, .. }))
                if owner == PACKED
        ),
        "{refused:?}"
    );
}

fn scene_pages(context: &GpuContext) -> ScenePages {
    let mut parts = settings().parts();
    parts.maximum_selected_pages = 1;
    parts.maximum_depth = 0;
    let source = TerrainPageSource {
        settings: worldrunner_render_plan::TerrainPageSettings::new(parts).unwrap(),
        slots: 1,
        budget: AllocationBudget(100_000),
        sample: Box::new(|_| {
            vec![LayerSample {
                color: [64, 128, 192, 255],
                normal: [0, 0, i16::MAX],
                roughness: 180,
                weight: 1,
            }]
        }),
    };
    ScenePages::new(
        context.device(),
        context.submission(),
        source,
        [0.0, 0.0, 4.0, 4.0],
    )
    .unwrap()
}

#[test]
fn capture_page_input_is_counted_while_the_capture_or_a_frame_holds_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let mut pages = scene_pages(&context);
    pages.prepare_capture(context.device()).unwrap();
    let prepared = owned(&census, CAPTURE);
    let mut frame = context.submission().begin(context.device()).unwrap();
    pages
        .prepare(context.device(), &mut frame, glam::Mat4::IDENTITY, [32, 32])
        .unwrap();
    frame.finish().submit().unwrap().index().unwrap();
    let cleared = while_in_flight(&context, || {
        pages.clear_capture();
        owned(&census, CAPTURE)
    });
    assert_eq!(
        [prepared, cleared, owned(&census, CAPTURE)],
        [INPUT_BYTES, INPUT_BYTES, 0],
        "prepared, cleared with its frame in flight, complete"
    );
}

#[test]
fn capture_page_input_without_room_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let mut pages = scene_pages(&context);
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = pages.prepare_capture(context.device());
    assert!(
        matches!(
            &refused,
            Err(FrameError::Memory(MemoryRefusal { owner, bytes: INPUT_BYTES, .. }))
                if owner == CAPTURE
        ),
        "{refused:?}"
    );
}

#[test]
fn page_upload_staging_is_counted_until_its_frame_completes() {
    const STAGING: &str = "ordered upload staging";
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cache = cache(&context);
    let census = context.submission().census().clone();
    let mut recorded = 0;
    upload_root(&context, &cache, |frame| {
        recorded = owned(&census, STAGING);
        frame.finish().submit().unwrap().index().unwrap();
    })
    .unwrap();
    let in_flight = while_in_flight(&context, || owned(&census, STAGING));
    assert_eq!(
        [recorded, in_flight, owned(&census, STAGING)],
        [INPUT_BYTES, INPUT_BYTES, 0],
        "recorded, in flight, complete"
    );
}
