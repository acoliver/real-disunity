//! The maps environment preparation creates count in the context's census.
use super::*;
use crate::frame_hold::{owned, while_in_flight};
use worldrunner_render_gpu::census::MemoryRefusal;
use worldrunner_render_gpu::submission::{PrepareError, PreparedFrame};

const CUBE: &str = "filtered environment";
const TABLE: &str = "integrated BRDF";
/// Three mips of six 4 by 4 `Rgba16Float` faces.
const CUBE_BYTES: u64 = (16 + 4 + 1) * 6 * 8;
const TABLE_BYTES: u64 = 4 * 4 * 8;

fn encode_maps(
    context: &crate::device::GpuContext,
    source: &wgpu::TextureView,
) -> Result<(PreparedFrame, PreparedEnvironmentMaps), PreparationError> {
    let mut maps = None;
    let frame = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            maps = Some(encode(
                context.device(),
                context.submission().census(),
                encoder,
                source,
                settings(),
                AllocationBudget(1_000_000),
            )?);
            Ok::<_, PreparationError>(())
        })
        .map_err(|error| match error {
            PrepareError::Preparation(error) => error,
            other => panic!("frame was not begun: {other}"),
        })?;
    Ok((frame, maps.expect("encoded maps")))
}

#[test]
fn environment_maps_are_counted_while_they_or_their_frame_live() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let source = source_cube(&context);
    let census = context.submission().census().clone();
    let held = || [owned(&census, CUBE), owned(&census, TABLE)];
    let (frame, maps) = encode_maps(&context, &source).unwrap();
    assert_eq!(held(), [CUBE_BYTES, TABLE_BYTES], "recorded");
    frame.submit().unwrap().index().unwrap();
    let in_flight = while_in_flight(&context, || {
        drop(maps);
        held()
    });
    assert_eq!(
        in_flight,
        [CUBE_BYTES, TABLE_BYTES],
        "dropped with their frame in flight"
    );
    assert_eq!(held(), [0, 0]);
}

#[test]
fn environment_maps_without_room_are_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let source = source_cube(&context);
    let census = context.submission().census().clone();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = encode_maps(&context, &source).map(drop);
    assert!(
        matches!(
            &refused,
            Err(PreparationError::Memory(MemoryRefusal { owner, bytes: CUBE_BYTES, .. }))
                if owner == CUBE
        ),
        "{refused:?}"
    );
}
