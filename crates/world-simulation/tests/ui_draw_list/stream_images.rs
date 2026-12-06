use std::sync::Arc;

use glam::{UVec2, Vec2};
use std::num::NonZeroU64;
use worldrunner_world_simulation::ui::{
    FontBook, UiColorModifier, UiDrawLimits, UiDrawList, UiError, UiImageOptions, UiLimits,
    UiOrder, UiRect, UiStreamFrame, UiStreamFrameKey, UiStreamImageId,
    presentation::{UiDrawKind, UiPresentation},
};

fn frame(id: u64, revision: u64, size: UVec2, planes: [Arc<Vec<u8>>; 3]) -> UiStreamFrame {
    UiStreamFrame::new(
        UiStreamFrameKey {
            id: UiStreamImageId(id),
            revision: NonZeroU64::new(revision).unwrap(),
        },
        size,
        planes,
    )
    .unwrap()
}

fn snapshot(size: UVec2, base: u8) -> [Arc<Vec<u8>>; 3] {
    let y = size.x as usize * size.y as usize;
    let c = size.x.div_ceil(2) as usize * size.y.div_ceil(2) as usize;
    [
        Arc::new(vec![base; y]),
        Arc::new(vec![base.wrapping_add(1); c]),
        Arc::new(vec![base.wrapping_add(2); c]),
    ]
}

#[test]
fn stream_frames_validate_planes_and_share_immutable_storage() {
    let size = UVec2::new(5, 3);
    let planes = snapshot(size, 7);
    let snapshot = frame(9, 1, size, planes.clone());
    let clone = snapshot.clone();
    assert_eq!(snapshot.size(), size);
    assert_eq!(snapshot.planes()[0].len(), 15);
    assert_eq!(snapshot.planes()[1].len(), 6);
    assert_eq!(snapshot.key(), clone.key());
    assert_eq!(snapshot, clone);
    assert!(Arc::ptr_eq(&snapshot.planes()[0], &clone.planes()[0]));
    assert_eq!(
        UiStreamFrame::new(
            UiStreamFrameKey {
                id: UiStreamImageId(9),
                revision: NonZeroU64::new(1).unwrap()
            },
            UVec2::ZERO,
            planes.clone(),
        ),
        Err(UiError::InvalidStreamFrame)
    );
    for bad in [
        [Arc::new(vec![0; 14]), planes[1].clone(), planes[2].clone()],
        [Arc::new(vec![0; 16]), planes[1].clone(), planes[2].clone()],
        [planes[0].clone(), Arc::new(vec![0; 5]), planes[2].clone()],
        [planes[0].clone(), Arc::new(vec![0; 7]), planes[2].clone()],
    ] {
        assert_eq!(
            UiStreamFrame::new(
                UiStreamFrameKey {
                    id: UiStreamImageId(9),
                    revision: NonZeroU64::new(2).unwrap()
                },
                size,
                bad,
            ),
            Err(UiError::InvalidStreamFrame)
        );
    }
}

#[test]
fn stream_draws_share_image_geometry_and_validate_presentation_snapshots() {
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut list = UiDrawList::new(
        UVec2::new(100, 80),
        &fonts,
        UiOrder {
            layer: 2,
            order: 3,
            first_hierarchy: 5,
        },
        UiDrawLimits::default(),
    )
    .unwrap();
    let planes = snapshot(UVec2::new(5, 3), 20);
    let image = frame(11, 1, UVec2::new(5, 3), planes.clone());
    list.push_clip(UiRect::new(0., 0., 50., 40.)).unwrap();
    list.push_modifier(UiColorModifier {
        color: [0.5; 4],
        alpha: 0.5,
    })
    .unwrap();
    let options = UiImageOptions {
        source: Some(UiRect::new(1., 0., 3., 2.)),
        flip: worldrunner_world_simulation::ui::UiFlip::XY,
        rotation_radians: 0.25,
        pivot: Vec2::new(0.25, 0.75),
        desaturation: 0.4,
        gamma: 1.7,
        ..Default::default()
    };
    list.image(&image, UiRect::new(10., 20., 30., 15.), options)
        .unwrap();
    list.image(&image, UiRect::new(10., 20., 30., 15.), options)
        .unwrap();
    list.pop_modifier().unwrap();
    list.pop_clip().unwrap();
    let presentation = list.finish().unwrap();
    assert_eq!(presentation.draws.len(), 2);
    assert_eq!(
        presentation.draws[0].kind,
        UiDrawKind::StreamImage(image.key())
    );
    assert_eq!(presentation.draws[0].texture, None);
    for (actual, expected) in presentation.draws[0]
        .uv_rect
        .iter()
        .zip([0.8, 2. / 3., 0.2, 0.])
    {
        assert!((actual - expected).abs() < 1e-6);
    }
    assert_eq!(presentation.draws[0].hierarchy_order, 5);
    assert_eq!(presentation.draws[0].clip_rect, [0, 40, 50, 40]);
    assert_eq!(
        presentation.draws[0].color.map(f32::to_bits),
        [0.5_f32, 0.5, 0.5, 0.25].map(f32::to_bits)
    );
    assert!((presentation.draws[0].gamma - 1.7).abs() < 1e-6);
    assert!((presentation.draws[0].desaturation - 0.4).abs() < 1e-6);
    assert_eq!(presentation.draws[0].corners, presentation.draws[1].corners);
    assert_eq!(presentation.streams.len(), 1);
    assert!(presentation.validate_streams().is_ok());

    let mut hidden = UiDrawList::new(
        UVec2::new(100, 80),
        &fonts,
        UiOrder::default(),
        UiDrawLimits::default(),
    )
    .unwrap();
    hidden
        .push_placement(worldrunner_world_simulation::ui::UiPlacement::Hidden)
        .unwrap();
    hidden
        .image(
            &image,
            UiRect::new(0., 0., 10., 10.),
            UiImageOptions::default(),
        )
        .unwrap();
    hidden.pop_modifier().unwrap();
    assert!(hidden.finish().unwrap().streams.is_empty());

    let mut invalid = presentation.clone();
    invalid.draws[0].gamma = f32::NAN;
    assert_eq!(invalid.validate_streams(), Err(UiError::InvalidGamma));
    let mut missing = presentation.clone();
    missing.streams.clear();
    assert_eq!(missing.validate_streams(), Err(UiError::MissingStreamFrame));

    let mut mismatched = presentation.clone();
    mismatched.streams.insert(
        image.key().id,
        frame(11, 2, image.size(), snapshot(image.size(), 40)),
    );
    assert_eq!(
        mismatched.validate_streams(),
        Err(UiError::MissingStreamFrame)
    );
}

#[test]
fn append_validates_streams_and_conflicts_atomically() {
    let size = UVec2::new(5, 3);
    let first_planes = snapshot(size, 10);
    let first = frame(3, 1, size, first_planes.clone());
    let same = frame(3, 1, size, first_planes);
    let conflicting = frame(3, 2, size, snapshot(size, 30));
    let conflicting_allocation = frame(3, 1, size, snapshot(size, 30));
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let make = |source: &UiStreamFrame| {
        let mut list = UiDrawList::new(
            UVec2::new(100, 80),
            &fonts,
            UiOrder::default(),
            UiDrawLimits::default(),
        )
        .unwrap();
        list.image(
            source,
            UiRect::new(0., 0., 5., 3.),
            UiImageOptions::default(),
        )
        .unwrap();
        list.finish().unwrap()
    };
    let mut combined = make(&first);
    combined.append(make(&same)).unwrap();
    assert_eq!(combined.draws.len(), 2);
    assert_eq!(combined.streams.len(), 1);
    let before = combined.clone();
    assert_eq!(
        combined.append(make(&conflicting)),
        Err(UiError::ConflictingStreamFrame)
    );
    assert_eq!(combined, before);
    assert_eq!(
        combined.append(make(&conflicting_allocation)),
        Err(UiError::ConflictingStreamFrame)
    );
    assert_eq!(combined, before);

    let mut malformed = UiPresentation::default();
    malformed.draws.push(before.draws[0].clone());
    assert_eq!(combined.append(malformed), Err(UiError::MissingStreamFrame));
    assert_eq!(combined, before);
}
