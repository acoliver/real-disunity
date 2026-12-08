//! A planned resource sprite and an unassigned renderer through the managed camera stack.

use serde_json::{Value, json};

use super::*;
use crate::shader_fixture::{SHADER_FILE, executable_shader};

const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];

fn texture(name: &str, [width, height]: [u32; 2], offset: u32) -> Value {
    json!({"type": "Texture2D", "name": name, "width": width, "height": height,
        "format": 4, "mip_count": 1, "readable": true, "color_space": 0,
        "filter_mode": 0, "wrap_u": 1, "wrap_v": 1, "wrap_w": 1, "aniso_level": 1, "mip_bias": 0,
        "data": {"file": "atlas.bin", "offset": offset, "size": width * height * 4}})
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    const INK: i64 = 7120;
    let rect = [1, 1, 2, 2];
    let resources = json!({
        "entries": [{"path": "fixture/sprite", "class": "GameObject", "asset": 0}],
        "assets": [
            {"type": "Prefab", "name": "Label", "plan": "sprite.json"},
            {"type": "Sprite", "name": "Label", "texture": {"$asset": 2}, "rect": rect,
             "texture_rect": rect, "texture_rect_offset": [0, 0], "packed": false,
             "border": [0, 0, 0, 0], "pivot": [0.5, 0.5], "pixels_per_unit": 4},
            texture("atlas", [4, 3], 0),
            {"type": "Material", "name": "Ink", "shader": 4, "render_queue": 3000,
             "keywords": [], "tags": [], "disabled_passes": [], "floats": [], "ints": [],
             "colors": [], "vectors": [["_ClipRect", [-1, -1, 1, 1]]],
             "textures": [{"name": "_MainTex", "texture": 5, "scale": [1, 1], "offset": [0, 0]}]},
            {"type": "Shader", "name": "fixture/ink", "render_queue": 3000,
             "pass_count": 2, "pass_names": ["", ""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": INK},
            texture("unrelated green", [1, 1], 48),
        ]
    });
    let prefab = json!({"scene": "Label", "assets": [], "objects": [{
        "name": "Label", "tag": "Untagged", "layer": 15, "template": true, "active": true,
        "parent": null, "rect": null, "position": [0, 0, 2], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1],
        "components": [{"type": "SpriteRenderer", "sprite_asset": 1, "material": 3,
            "color": [1, 0, 1, 1], "enabled": true, "flip_x": true, "flip_y": false, "sorting_order": 0}]
    }]});
    let shader = super::world_canvas::canvas_shader(&["Opaque", "SpriteInk"]);
    let (stage, request) = stage_fixture(
        "world-sprite.fixture",
        &resources,
        vec![executable_shader(INK, &shader)],
    );
    std::fs::write(stage.path().join("sprite.json"), prefab.to_string()).unwrap();
    let rgba = |[r, g, b]: [u8; 3]| [r, g, b, 255];
    let guard = rgba([0, 255, 0]);
    let atlas = [
        guard,
        guard,
        guard,
        guard,
        guard,
        rgba([255, 255, 0]),
        rgba([0, 255, 255]),
        guard,
        guard,
        // RGBA32 alpha 192 passes the cutout and combines with the 0.5 tint to make 96/255.
        [255, 0, 255, 192],
        [255, 255, 255, 192],
        guard,
        guard,
    ];
    std::fs::write(stage.path().join("atlas.bin"), atlas.as_flattened()).unwrap();
    (stage, request)
}

#[test]
fn retained_world_sprite_draws_in_the_camera_stack() {
    let _turn = fixture_turn();
    let (stage, request) = fixture();
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &window(&[0]));
    run_frames(viewer, &mut driver, gpu);
    let captures = driver.script.finish().unwrap();
    let ui = driver.host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 1, "only the screen canvas enters the UI");
    let report = driver.gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let raw = driver.gpu.capture_camera_target(0);
    let composed = capture_of(&captures, 0);
    assert_eq!(raw.rgb(16, 24), BLUE, "before screen UI");
    assert_eq!(composed.rgb(16, 24), [0, 255, 0], "screen UI control");
    assert_eq!(report.lists["culling records"], 1);
    assert_eq!(
        report.lists["renderers kept by culling"], 3,
        "camera mask and template exclusion"
    );
    assert_eq!(report.lists["left out: layer mask"], 1);
    assert_eq!(
        report.lists.get("planned draws with pass tag SpriteInk"),
        Some(&1),
        "{report:?}"
    );
    for image in [&raw, composed] {
        assert_eq!(image.rgb(10, 52), BLUE, "flipped cyan texel times magenta");
        assert_eq!(
            image.rgb(22, 52),
            [255, 0, 0],
            "flipped yellow texel times magenta"
        );
        assert_eq!(image.rgb(10, 44), [255, 0, 255], "upper atlas row");
        assert_eq!(image.rgb(16, 9), BLUE, "rejected by camera mask");
        assert_eq!(image.rgb(48, 9), BLUE, "rejected by list mask");
        assert_eq!(image.rgb(16, 39), BLUE, "outside the scaled sprite");
        assert_eq!(image.rgb(48, 48), WHITE, "closer opaque mesh");
    }
    let default_draws = report
        .lists
        .get("planned draws with pass tag SRPDefaultUnlit")
        .copied()
        .unwrap_or_default();
    let default_pixels = [&raw, composed].map(|image| [image.rgb(54, 44), image.rgb(42, 44)]);
    assert_eq!(
        (default_draws, default_pixels),
        (1, [[[0, 165, 207], [0, 0, 207]]; 2]),
        "default pass count and raw/composited pixels: RGBA32 alpha 192 times half-alpha green over blue; {:?}",
        report.failures
    );
    assert_eq!(report.list_draws, 3, "one opaque draw and two sprite draws");
}
