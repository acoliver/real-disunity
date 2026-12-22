use super::{Driver, host};

#[test]
fn windowless_statistics_track_the_census_after_resize() {
    let mut driver = Driver::default();
    let mut host = host(crate::renderer::retained_tests::source());
    host.options.window_size_unit = crate::WindowSizeUnit::Physical;
    let mut run = host.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let first = run.host().statistics().unwrap().resident_bytes.total();
    assert!(first > 0);
    run.resize([128, 96]).unwrap();
    assert!(run.frame_settled().unwrap());
    let larger = run.host().statistics().unwrap().resident_bytes.total();
    assert!(
        larger > first,
        "resize should increase census bytes: {first} -> {larger}"
    );
    run.resize([64, 64]).unwrap();
    assert!(run.frame_settled().unwrap());
    let restored = run.host().statistics().unwrap().resident_bytes.total();
    assert_eq!(
        restored, first,
        "returning to the original extent should release replaced allocations"
    );
    run.shutdown().unwrap();
}

#[test]
fn windowless_statistics_report_resident_bytes_by_class() {
    use crate::ResourceClass;
    let mut driver = Driver::default();
    let host = host(crate::renderer::retained_tests::source());
    let mut run = host.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let resident = run.host().statistics().unwrap().resident_bytes.clone();
    // The scene's placements are drawn from instance buffers, which the census counts.
    assert!(resident.get(ResourceClass::Instance) > 0, "{resident}");
    assert_eq!(
        resident.total(),
        resident
            .classes()
            .map(|(_, bytes)| u128::from(bytes))
            .sum::<u128>()
    );
    run.shutdown().unwrap();
}

#[test]
fn windowless_steady_frames_reuse_upload_staging() {
    let mut driver = Driver::default();
    let host = host(crate::renderer::retained_tests::source());
    let mut run = host.windowless(&mut driver, None).unwrap();
    let mut staging = Vec::new();
    // A frame is skipped while every flight slot is busy; polling lets earlier frames retire.
    let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
    while staging.len() < 24 {
        assert!(std::time::Instant::now() < deadline, "{staging:?}");
        if run.frame_settled().unwrap() {
            staging.push(run.host().statistics().unwrap().upload_staging);
        } else {
            run.poll().unwrap();
        }
    }
    // Every frame uploads at least its frame uniforms through the staging.
    assert!(
        staging
            .windows(2)
            .all(|pair| pair[1].uploads > pair[0].uploads),
        "{staging:?}"
    );
    // Admission bounds the frames in flight, but a submitted chunk is free again only once its
    // mapping callback has run, which depends on when the device is polled, so whether and
    // when the in-flight frames create more chunks is timing. Once the device is idle every
    // chunk's mapping has completed, and a frame that starts on an idle device creates none.
    let in_flight = staging[23].chunks_created;
    let mut settled = Vec::new();
    while settled.len() < 8 {
        assert!(std::time::Instant::now() < deadline, "{settled:?}");
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        if run.frame_settled().unwrap() {
            settled.push(run.host().statistics().unwrap().upload_staging);
        } else {
            run.poll().unwrap();
        }
    }
    assert!(
        settled
            .iter()
            .all(|stats| stats.chunks_created == in_flight),
        "in flight {staging:?}, settled {settled:?}"
    );
    let resident = run.host().statistics().unwrap().resident_bytes.clone();
    assert_eq!(
        resident.get(crate::ResourceClass::Staging),
        settled[7].bytes,
        "{resident}"
    );
    run.shutdown().unwrap();
}
