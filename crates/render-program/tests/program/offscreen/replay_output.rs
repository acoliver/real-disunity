//! A build that keeps draw lists from an earlier one draws what a fresh build of the same frame
//! draws, whatever happened between the two.

use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::{
    Clear, GlobalState, ListDraw, Mesh, OffscreenFrame, Record, SubMesh,
};
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer, OffscreenError};
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::{no_cull, two_passes};

use super::camera::{SHADER, TARGET, fixture, render};
use super::lists::{item, list, whole};
use super::rig::{BLUE, CLEAR, CYAN, GREEN, QUAD, RED, Rig, layer, pixel, quad, texture};

const SPARE: TextureId = TextureId(12);
const ABSENT: TextureId = TextureId(999);
const TRIANGLE: MeshId = MeshId(7);
const LEFT: (u32, u32) = (1, 3);
const RIGHT: (u32, u32) = (6, 3);

type Setup = fn(&mut Rig) -> OffscreenFrame;

fn clear(target: TextureId) -> Record {
    Record::Clear {
        target: whole(target),
        clear: Clear {
            color: Some([1.0, 1.0, 0.0, 1.0]),
            depth: None,
            stencil: None,
        },
    }
}

fn one_list(draw: ListDraw) -> Vec<Record> {
    vec![clear(TARGET), list(whole(TARGET), vec![draw])]
}

fn empty_of(frame: &OffscreenFrame) -> OffscreenFrame {
    OffscreenFrame {
        records: Vec::new(),
        ..frame.clone()
    }
}

/// A clear and one list that draws the red renderer over the left half.
fn base(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = fixture(rig, 0);
    frame.records = one_list(item(1, None));
    frame
}

/// Builds the frame twice, so that the second build settles what the first one declared.
fn warm(rig: &mut Rig, frame: &OffscreenFrame) {
    render(rig, frame);
    render(rig, frame);
}

/// What a rig that has built nothing draws for `frame`, with the shaders and meshes of `setup`.
fn cold(setup: Setup, frame: &OffscreenFrame) -> Vec<u8> {
    let mut rig = Rig::new();
    setup(&mut rig);
    render(&mut rig, frame)
}

fn run_sync(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<u8> {
    let offer = BuildOffer {
        kind: BuildKind::Sync,
        ..BuildOffer::default()
    };
    let mut operations = rig
        .state
        .build_offer(&mut rig.runtime, &rig.arena, frame, offer, None)
        .expect("the synchronous segment builds");
    let image = operations.read_back(TARGET, 0, 0).unwrap();
    let encoder = rig.gpu.authority.begin(&rig.gpu.device).unwrap();
    operations
        .admit(&encoder)
        .unwrap()
        .prepare_authored(encoder)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    image.bytes(&rig.gpu.device)
}

#[test]
fn a_synchronous_segment_draws_its_own_list_and_leaves_the_frame_as_it_was() {
    let mut rig = Rig::new();
    let frame = base(&mut rig);
    warm(&mut rig, &frame);
    let expected = cold(base, &frame);
    assert_eq!(pixel(&expected, 8, LEFT), RED);
    let segments = [
        (item(1, Some(2)), BLUE, CLEAR),
        (item(2, Some(1)), CLEAR, RED),
    ];
    for (round, (draw, left, right)) in segments.into_iter().enumerate() {
        let segment = OffscreenFrame {
            records: one_list(draw),
            ..frame.clone()
        };
        let side = run_sync(&mut rig, &segment);
        assert_eq!(pixel(&side, 8, LEFT), left, "segment, round {round}");
        assert_eq!(pixel(&side, 8, RIGHT), right, "segment, round {round}");
        assert_eq!(render(&mut rig, &frame), expected, "frame, round {round}");
    }
}

/// The base frame with a shader whose first pass has a bluer variant under `K_BLUER`, and after
/// the clear: the global keywords, an empty list, a list clipped away and the drawing list.
fn keyworded(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = base(rig);
    let synthetic = no_cull(two_passes());
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
    let mut clipped = list(whole(TARGET), vec![item(2, None)]);
    if let Record::Draws(draws) = &mut clipped {
        Arc::make_mut(draws).raster.scissor = Some([4096.0, 0.0, 1.0, 1.0]);
    }
    frame.records = vec![
        clear(TARGET),
        Record::Globals(Arc::default()),
        list(whole(TARGET), Vec::new()),
        clipped,
        list(whole(TARGET), vec![item(1, None)]),
    ];
    frame
}

#[test]
fn a_keyword_set_before_the_lists_changes_the_drawn_one_and_leaves_the_others_empty() {
    let mut rig = Rig::new();
    let mut frame = keyworded(&mut rig);
    warm(&mut rig, &frame);
    let before = render(&mut rig, &frame);
    assert_eq!(pixel(&before, 8, LEFT), RED);
    frame.records[1] = Record::Globals(Arc::new(GlobalState {
        keywords: vec!["K_BLUER".to_owned()],
        ..GlobalState::default()
    }));
    let after = render(&mut rig, &frame);
    // The variant adds 0.25 to blue, which an RGBA8 texel stores as 64.
    assert_eq!(pixel(&after, 8, LEFT), [255, 0, 64, 255]);
    assert_eq!(pixel(&after, 8, RIGHT), CLEAR);
    assert_eq!(after, cold(keyworded, &frame));
}

#[test]
fn lists_that_move_or_return_after_an_empty_frame_draw_what_a_fresh_build_draws() {
    let mut rig = Rig::new();
    let mut frame = base(&mut rig);
    let globals = Record::Globals(Arc::clone(&frame.globals));
    let first = || list(whole(TARGET), vec![item(1, None)]);
    let second = |material| list(whole(TARGET), vec![item(2, material)]);
    frame.records = vec![clear(TARGET), globals.clone(), first(), second(None)];
    warm(&mut rig, &frame);
    // The first list moves to the record the second one had, while the second one changes.
    let removed = vec![clear(TARGET), first(), second(Some(1))];
    let inserted = vec![
        clear(TARGET),
        globals.clone(),
        globals.clone(),
        first(),
        second(Some(1)),
    ];
    for (name, records) in [("removed", removed), ("inserted", inserted)] {
        frame.records = records;
        let image = render(&mut rig, &frame);
        assert_eq!(pixel(&image, 8, LEFT), RED, "globals {name}");
        assert_eq!(pixel(&image, 8, RIGHT), RED, "globals {name}");
        assert_eq!(image, cold(base, &frame), "globals {name}");
    }
    drop(rig.build(&empty_of(&frame)).unwrap());
    frame.materials.get_mut(&MaterialId(1)).unwrap().properties =
        layer(&[("_Tint", [0.0, 1.0, 0.0, 1.0])]);
    let image = render(&mut rig, &frame);
    assert_eq!(pixel(&image, 8, LEFT), GREEN, "after an empty frame");
    assert_eq!(pixel(&image, 8, RIGHT), GREEN, "after an empty frame");
    assert_eq!(image, cold(base, &frame), "after an empty frame");
}

fn global_tint(frame: &mut OffscreenFrame, tint: [f32; 4]) {
    Arc::make_mut(&mut frame.globals).values = layer(&[("_Tint", tint)]);
}

fn triangle() -> Mesh {
    Mesh {
        sub_meshes: vec![SubMesh {
            first: 0,
            count: 3,
            base_vertex: 0,
        }],
        ..quad(0.5)
    }
}

/// The base frame with its colour from a global, and a one-triangle mesh beside the quad.
fn globally_tinted(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = base(rig);
    frame.materials.get_mut(&MaterialId(1)).unwrap().properties = PropertyLayer::default();
    global_tint(&mut frame, [0.0, 1.0, 0.0, 1.0]);
    rig.state
        .set_mesh(&mut rig.runtime, TRIANGLE, &triangle())
        .unwrap();
    frame
}

type Change = fn(&mut Rig, &mut OffscreenFrame);
type Probes = [((u32, u32), [u8; 4]); 2];

fn name_the_triangle(_: &mut Rig, frame: &mut OffscreenFrame) {
    frame.renderers.get_mut(&RendererId(1)).unwrap().mesh = TRIANGLE;
}

fn replace_the_quad(rig: &mut Rig, _: &mut OffscreenFrame) {
    rig.state
        .set_mesh(&mut rig.runtime, QUAD, &triangle())
        .unwrap();
}

fn widen_the_target(_: &mut Rig, frame: &mut OffscreenFrame) {
    frame.render_textures[0].size = [16, 8];
}

#[test]
fn a_global_value_changed_along_with_another_input_hides_neither_change() {
    // The triangle covers (0, 3) and not (3, 4), whichever way up the rows run.
    let halved: Probes = [((0, 3), CYAN), ((3, 4), CLEAR)];
    let widened: Probes = [((7, 3), CYAN), ((8, 3), CLEAR)];
    let cases: [(&str, Change, u32, Probes); 3] = [
        ("another mesh", name_the_triangle, 8, halved),
        ("new mesh storage", replace_the_quad, 8, halved),
        ("a wider target", widen_the_target, 16, widened),
    ];
    for (name, change, width, probes) in cases {
        let mut rig = Rig::new();
        let mut frame = globally_tinted(&mut rig);
        warm(&mut rig, &frame);
        global_tint(&mut frame, [0.0, 1.0, 1.0, 1.0]);
        change(&mut rig, &mut frame);
        let image = rig
            .run(&frame, &[(TARGET, 0, 0)])
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .remove(0);
        for (at, expected) in probes {
            assert_eq!(pixel(&image, width, at), expected, "{name} at {at:?}");
        }
        let mut fresh_rig = Rig::new();
        let mut fresh = globally_tinted(&mut fresh_rig);
        change(&mut fresh_rig, &mut fresh);
        assert_eq!(image, render(&mut fresh_rig, &frame), "{name}");
    }
}

fn assert_absent(error: &OffscreenError) {
    assert!(
        matches!(error, OffscreenError::UnknownTexture(id) if *id == ABSENT),
        "{error}"
    );
}

#[test]
fn a_diagnostic_check_and_a_refused_frame_leave_the_next_frame_as_it_was() {
    let mut rig = Rig::new();
    let mut frame = base(&mut rig);
    frame.render_textures.push(texture(SPARE.0, [8, 8]));
    warm(&mut rig, &frame);
    let expected = render(&mut rig, &frame);

    let writes_spare = OffscreenFrame {
        records: vec![clear(SPARE)],
        ..frame.clone()
    };
    rig.state
        .check(&mut rig.runtime, &rig.arena, &writes_spare)
        .expect("the check accepts a valid frame");
    let mut invalid = writes_spare;
    invalid
        .records
        .push(Record::GenerateMips { texture: ABSENT });
    let error = rig
        .state
        .check(&mut rig.runtime, &rig.arena, &invalid)
        .expect_err("the check refuses mips of an absent texture");
    assert_absent(&error);
    let Err(refusal) = rig.state.build(&mut rig.runtime, &rig.arena, &invalid) else {
        panic!("mips of an absent texture build");
    };
    assert_eq!(refusal.record, Some(1));
    assert_absent(&refusal.error);

    assert!(
        rig.state.render_texture_is_unwritten(SPARE),
        "neither the check nor the refused frame ran"
    );
    assert_eq!(render(&mut rig, &frame), expected);
    assert_eq!(expected, cold(base, &frame));
}
