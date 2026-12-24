//! A frame that changes what keys a pipeline, or repeats its records, draws what a caller asked.

use worldrunner_render_program::ids::MaterialId;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::fixed;
use worldrunner_render_program::unity::synthetic::shaders::{camera_passes, no_cull, two_passes};

use super::camera::{CAMERA, LEFT, SHADER, TARGET, halves, render};
use super::rig::{BLUE, CLEAR, RED, Rig, pixel};

/// The layers of the left and right renderer.
const BOTH: u32 = (1 << LEFT) | (1 << 2);

/// The two halves with a shader that culls back faces, so the camera's front face decides whether
/// either is drawn.
fn culled_halves(rig: &mut Rig) -> OffscreenFrame {
    let frame = halves(rig, BOTH);
    let mut synthetic = camera_passes();
    for pass in &mut synthetic.shader.parsed.sub_shaders[0].passes {
        pass.state.depth.cull = fixed(2.0);
    }
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
    frame
}

fn halves_of(image: &[u8]) -> [[u8; 4]; 2] {
    [pixel(image, 8, (1, 4)), pixel(image, 8, (6, 4))]
}

#[test]
fn a_front_face_change_between_builds_culls_the_other_winding() {
    let mut rig = Rig::new();
    let mut frame = culled_halves(&mut rig);
    let mut drawn = Vec::new();
    for face in [
        wgpu::FrontFace::Cw,
        wgpu::FrontFace::Ccw,
        wgpu::FrontFace::Cw,
    ] {
        frame.cameras.get_mut(&CAMERA).unwrap().front_face = face;
        drawn.push(halves_of(&render(&mut rig, &frame)));
    }
    // The quad has one winding, so exactly one of the two front faces keeps it.
    let (kept, culled) = if drawn[0] == [CLEAR; 2] {
        (drawn[1], drawn[0])
    } else {
        (drawn[0], drawn[1])
    };
    assert_eq!(kept, [RED, BLUE]);
    assert_eq!(culled, [CLEAR; 2]);
    assert_eq!(drawn[2], drawn[0], "the first front face again");
}

/// The two halves drawn by a shader whose `K_BLUER` variant adds a quarter of blue.
fn keyword_halves(rig: &mut Rig) -> OffscreenFrame {
    let frame = halves(rig, BOTH);
    let synthetic = no_cull(two_passes());
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
    frame
}

#[test]
fn repeated_camera_records_take_a_materials_new_keyword_and_leave_the_other_material() {
    let mut rig = Rig::new();
    let mut frame = keyword_halves(&mut rig);
    frame.records = (0..16)
        .map(|_| Record::CameraRender {
            camera: CAMERA,
            target: TARGET,
        })
        .collect();
    assert_eq!(halves_of(&render(&mut rig, &frame)), [RED, BLUE]);
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .keywords
        .push("K_BLUER".to_owned());
    let [left, right] = halves_of(&render(&mut rig, &frame));
    assert_eq!((left[0], left[1], left[3]), (255, 0, 255), "{left:?}");
    assert!((63..=65).contains(&left[2]), "a quarter of blue: {left:?}");
    assert_eq!(right, BLUE);
}
