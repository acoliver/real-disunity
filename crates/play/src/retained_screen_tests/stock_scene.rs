//! While the window shows the game's own screen, the viewer holds no copy of the stock scene.
//!
//! The fixture has a mesh whose material has a main texture, which the stock scene draws, and a
//! script that draws the screen from its fourth update on. The viewer's resource tables and
//! objects are what a full replacement would upload, so a mesh, texture or object left in them
//! is a copy on the shared device that counts against Play's budget and nothing samples.

use super::*;

/// The textures and meshes the viewer's scene holds and its objects. The opening scene holds the
/// white texture and no meshes or objects.
fn held(viewer: &RetainedHost) -> (usize, usize, usize) {
    let (resources, meshes) = viewer.resource_tables().expect("the viewer has a scene");
    (
        resources.textures().len(),
        meshes.len(),
        viewer.objects().count(),
    )
}

fn viewer_and_driver() -> (RetainedHost, PlayerRetainedDriver) {
    let mut asked = window(&[]);
    asked.max_frames = Some(12);
    let (viewer, driver, _) = start_fixture("screen-mesh.fixture", &asked);
    (viewer, driver)
}

#[test]
fn the_viewer_frees_the_stock_scene_when_the_game_screen_appears_and_keeps_the_camera() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = viewer_and_driver();

    step_frame(&mut viewer, &mut driver, 0).unwrap();
    assert!(
        driver.gpu.game_screen().is_none(),
        "the script has not drawn the screen yet"
    );
    assert_eq!(
        held(&viewer),
        (2, 1, 1),
        "with no screen the viewer holds the textured mesh: the white texture and the main texture"
    );
    assert!(
        driver.start.following(),
        "the window follows the game's camera"
    );

    let mut frame = 1;
    while driver.gpu.game_screen().is_none() {
        assert!(frame < 8, "the screen was never offered");
        step_frame(&mut viewer, &mut driver, frame).unwrap();
        frame += 1;
    }
    step_frame(&mut viewer, &mut driver, frame).unwrap();

    assert_eq!(
        held(&viewer),
        (1, 0, 0),
        "with the screen offered the viewer holds only the white texture, no mesh and no object"
    );
    assert!(
        driver.sprites.textures.is_empty(),
        "the converted copy of the mesh's texture is released too: {:?}",
        driver.sprites.textures.keys().collect::<Vec<_>>()
    );
    assert!(driver.start.following(), "the camera is still the game's");

    step_frame(&mut viewer, &mut driver, frame + 1).unwrap();
    assert_eq!(held(&viewer), (1, 0, 0), "later frames send no stock scene");
    assert!(driver.sprites.textures.is_empty());
}
