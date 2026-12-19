//! The report's census lines read as they always did, and an update that counts what an earlier
//! one counted builds no census text again.

use super::super::super::census_text;
use super::super::support::snapshot;
use super::*;

/// A world with a clear before any target is bound, then a bound target and renderers of which one
/// lacks its mesh and one has no pass the list asks for.
fn world_with_skips_and_left_out_renderers() -> World {
    let mut world = world();
    let [lit, unlit, _] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (1, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (2, 0, Vec3::ZERO), &[unlit], None);
    world
        .record_offscreen(OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value: [0.25, 0.5, 0.75, 1.0],
            depth_value: 0.5,
            stencil_value: 3,
        })
        .unwrap();
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    world
}

fn adapt_without_a_mesh(world: &mut World) -> Adapted {
    let snapshot = snapshot(world);
    let mut available = with_modes(&snapshot);
    available.meshes.remove(&(MESH + 1));
    adapt(&snapshot, &available, &Settings::default())
}

#[test]
fn the_census_lines_of_skipped_records_and_left_out_renderers_keep_their_text() {
    let mut world = world_with_skips_and_left_out_renderers();
    let adapted = adapt_without_a_mesh(&mut world);
    let report = &adapted.report;
    assert_eq!(
        report.skipped_by_kind,
        counts(&[("ClearRenderTarget: UnboundTarget", 1)])
    );
    assert_eq!(
        report.lists.left_out,
        counts(&[
            ("no pass with the list's tags", 1),
            ("renderer MeshUnavailable", 1),
        ])
    );
    let formats: Vec<_> = report
        .census
        .keys()
        .filter(|line| line.starts_with("frame render texture of format "))
        .collect();
    assert!(!formats.is_empty(), "{:?}", report.census);
    for line in formats {
        let code = line.trim_start_matches("frame render texture of format ");
        assert!(code.parse::<u32>().is_ok(), "{line}");
    }
}

#[test]
fn an_update_that_counts_what_the_last_one_counted_builds_no_census_text() {
    // A snapshot takes the world's recorded work, so each update gets a world of its own.
    let mut world = world_with_skips_and_left_out_renderers();
    let mut next = world_with_skips_and_left_out_renderers();
    census_text::forget();
    let before_first = census_text::formatted();
    let first = adapt_without_a_mesh(&mut world);
    let first_built = census_text::formatted() - before_first;
    assert!(first_built > 0, "the first update has texts to build");
    let before_second = census_text::formatted();
    let second = adapt_without_a_mesh(&mut next);
    assert_eq!(census_text::formatted() - before_second, 0);
    assert!(!second.report.skipped_by_kind.is_empty());
    assert_eq!(first.report.skipped_by_kind, second.report.skipped_by_kind);
    assert_eq!(first.report.lists.left_out, second.report.lists.left_out);
    assert_eq!(first.report.census, second.report.census);
    assert_eq!(first.report.global_textures, second.report.global_textures);
}
