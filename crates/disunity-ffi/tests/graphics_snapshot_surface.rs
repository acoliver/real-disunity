//! Graphics extraction is internal to the linked Rust engine image.

#[test]
fn the_c_abi_does_not_export_a_graphics_snapshot_reader() {
    let surface = include_str!("../abi/surface.g.txt");
    assert!(
        !surface
            .lines()
            .any(|line| line.starts_with("fn disunity_graphics_snapshot(")),
        "the C ABI still exports the byte snapshot reader"
    );
}
