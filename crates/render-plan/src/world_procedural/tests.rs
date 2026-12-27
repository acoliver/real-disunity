use super::*;

const VERTEX: WorldProceduralVertex = WorldProceduralVertex {
    position_m: [1.0, 2.0, 3.0],
    srgb_rgba: [64, 128, 192, 128],
    uv: [u16::MAX, 0],
};
const HARD: WorldProceduralMaterial = WorldProceduralMaterial::AlphaDepthTested;
const SOFT: WorldProceduralMaterial = WorldProceduralMaterial::AlphaSoftOcclusion {
    fade_distance_m: 0.33,
};

#[test]
fn submission_preserves_overlapping_mesh_order_and_ranges() {
    let mut list = WorldProceduralFrame::default();
    assert!(list.draws().is_empty());
    let other = WorldProceduralVertex {
        srgb_rgba: [255; 4],
        ..VERTEX
    };
    list.submit(&[VERTEX; 3], SOFT).unwrap();
    list.submit(&[other; 6], HARD).unwrap();
    list.submit(&[other; 3], SOFT).unwrap();
    assert_eq!(
        list.draws(),
        &[
            WorldProceduralDraw {
                vertices: 0..3,
                material: SOFT,
                topology: WorldProceduralTopology::TriangleList,
            },
            WorldProceduralDraw {
                vertices: 3..9,
                material: HARD,
                topology: WorldProceduralTopology::TriangleList,
            },
            WorldProceduralDraw {
                vertices: 9..12,
                material: SOFT,
                topology: WorldProceduralTopology::TriangleList,
            },
        ]
    );
    assert_eq!(&list.vertices()[0..3], &[VERTEX; 3]);
    assert_eq!(&list.vertices()[3..12], &[other; 9]);
}

#[test]
fn rejected_submissions_leave_the_previous_draws_unchanged() {
    let mut list = WorldProceduralFrame::default();
    list.submit(&[VERTEX; 3], SOFT).unwrap();
    let before = list.clone();
    for count in [0, 1, 4] {
        assert_eq!(
            list.submit(&[VERTEX; 4][..count], HARD),
            Err(WorldProceduralError::TriangleList)
        );
    }
    let bad = WorldProceduralVertex {
        position_m: [f32::NAN, 0.0, 0.0],
        ..VERTEX
    };
    assert_eq!(
        list.submit(&[bad; 3], HARD),
        Err(WorldProceduralError::Position)
    );
    for fade_distance_m in [0.0, -0.1, f32::INFINITY, f32::NAN] {
        let material = WorldProceduralMaterial::AlphaSoftOcclusion { fade_distance_m };
        assert_eq!(
            list.submit(&[VERTEX; 3], material),
            Err(WorldProceduralError::FadeDistance)
        );
    }
    assert_eq!(list, before);
}

#[test]
fn line_pairs_and_mixed_material_draws_keep_insertion_order() {
    let mut frame = WorldProceduralFrame::default();
    let grid = WorldProceduralMaterial::CellGrid {
        fade_distance_m: 2.0,
        glow_opacity: 0.3,
        glow_falloff: 20.0,
        glow_feather: 10.0,
        line_thickness_m: 0.01,
        spacing_m: 1.2,
        line_offset_m: 0.3,
    };
    let edge = WorldProceduralMaterial::EdgeGlow {
        fade_distance_m: 2.0,
        glow_opacity: 0.7,
        line_thickness: 0.1,
        line_opacity: 0.8,
    };
    frame.submit(&[VERTEX; 3], grid).unwrap();
    frame.submit_lines(&[VERTEX; 2], false).unwrap();
    frame.submit(&[VERTEX; 3], edge).unwrap();
    frame.submit_lines(&[VERTEX; 4], true).unwrap();
    assert_eq!(frame.draws().len(), 4);
    assert_eq!(frame.draws()[0].vertices, 0..3);
    assert_eq!(frame.draws()[1].vertices, 3..5);
    assert_eq!(frame.draws()[2].vertices, 5..8);
    assert_eq!(frame.draws()[3].vertices, 8..12);
    assert_eq!(frame.draws()[1].topology, WorldProceduralTopology::LineList);
    assert_eq!(
        frame.draws()[1].material,
        WorldProceduralMaterial::AlphaIgnoringDepth
    );
    assert_eq!(
        frame.draws()[3].material,
        WorldProceduralMaterial::AlphaDepthTested
    );
}

#[test]
fn rejected_lines_and_invalid_materials_leave_the_frame_unchanged() {
    let mut frame = WorldProceduralFrame::default();
    frame.submit(&[VERTEX; 3], SOFT).unwrap();
    let before = frame.clone();
    assert_eq!(
        frame.submit_lines(&[VERTEX; 3], false),
        Err(WorldProceduralError::LineList)
    );
    let invalid = [
        WorldProceduralMaterial::CellGrid {
            fade_distance_m: 0.0,
            glow_opacity: 0.3,
            glow_falloff: 20.0,
            glow_feather: 10.0,
            line_thickness_m: 0.01,
            spacing_m: 1.2,
            line_offset_m: 0.3,
        },
        WorldProceduralMaterial::CellGrid {
            fade_distance_m: 2.0,
            glow_opacity: f32::NAN,
            glow_falloff: 20.0,
            glow_feather: 10.0,
            line_thickness_m: 0.01,
            spacing_m: 1.2,
            line_offset_m: 0.3,
        },
        WorldProceduralMaterial::CellGrid {
            fade_distance_m: 2.0,
            glow_opacity: 0.3,
            glow_falloff: 20.0,
            glow_feather: 10.0,
            line_thickness_m: 1.2,
            spacing_m: 1.2,
            line_offset_m: 0.3,
        },
        WorldProceduralMaterial::CellGrid {
            fade_distance_m: 2.0,
            glow_opacity: 0.3,
            glow_falloff: 20.0,
            glow_feather: 10.0,
            line_thickness_m: 0.01,
            spacing_m: 1.2,
            line_offset_m: f32::INFINITY,
        },
        WorldProceduralMaterial::EdgeGlow {
            fade_distance_m: 2.0,
            glow_opacity: 0.7,
            line_thickness: 1.0,
            line_opacity: 0.8,
        },
        WorldProceduralMaterial::EdgeGlow {
            fade_distance_m: 2.0,
            glow_opacity: 0.7,
            line_thickness: 0.1,
            line_opacity: f32::NAN,
        },
    ];
    for material in invalid {
        assert_eq!(
            frame.submit(&[VERTEX; 3], material),
            Err(WorldProceduralError::MaterialParameter)
        );
        assert_eq!(frame, before);
    }
}

#[test]
fn vertex_and_draw_budgets_are_bounded_independently() {
    let mut list = WorldProceduralFrame::default();
    let count = MAX_VERTICES / 3 * 3;
    list.submit(&vec![VERTEX; count], HARD).unwrap();
    assert_eq!(
        list.submit(&[VERTEX; 3], HARD),
        Err(WorldProceduralError::Budget)
    );
    assert_eq!(list.vertices().len(), count);
    assert_eq!(list.draws().len(), 1);

    let mut list = WorldProceduralFrame::default();
    for _ in 0..MAX_DRAWS {
        list.submit(&[VERTEX; 3], HARD).unwrap();
    }
    assert_eq!(
        list.submit(&[VERTEX; 3], HARD),
        Err(WorldProceduralError::Budget)
    );
    assert_eq!(list.vertices().len(), MAX_DRAWS * 3);
    assert_eq!(list.draws().len(), MAX_DRAWS);
}
