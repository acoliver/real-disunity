use worldrunner_texture::surface::{
    Palette, Rgba, RowOrder, Surface, SurfaceError, SurfaceFormat, TransparentKey,
};

const fn word(r: u8, g: u8, b: u8, a: u8) -> u32 {
    Rgba::new(r, g, b, a).to_word()
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
    Rgba::new(r, g, b, a)
}

#[test]
fn rgba_word_conversions_use_red_in_the_high_byte() {
    assert_eq!(rgba(1, 2, 3, 4).to_word(), 0x0102_0304);
    assert_eq!(Rgba::from_word(0xaabb_ccdd), rgba(0xaa, 0xbb, 0xcc, 0xdd));
    assert_eq!(
        Rgba::from_word(rgba(9, 8, 7, 6).to_word()),
        rgba(9, 8, 7, 6)
    );
    assert_eq!(Rgba::from_word(0), rgba(0, 0, 0, 0));
}

#[test]
fn new_surfaces_are_zero_filled_and_indexed_palettes_start_white() {
    let indexed = Surface::new(SurfaceFormat::Indexed8, 2, 2).unwrap();
    assert_eq!(indexed.format(), SurfaceFormat::Indexed8);
    assert_eq!(indexed.width(), 2);
    assert_eq!(indexed.height(), 2);
    assert_eq!(indexed.stride(), 2);
    assert_eq!(indexed.indexes().unwrap(), &[0, 0, 0, 0]);
    assert_eq!(
        indexed.palette().unwrap().entries(),
        &[rgba(255, 255, 255, 255); 256]
    );
    assert_eq!(indexed.transparent_key(), None);
    assert!(matches!(
        indexed.words(),
        Err(SurfaceError::WrongFormat { .. })
    ));

    let words = Surface::new(SurfaceFormat::Rgba8, 2, 2).unwrap();
    assert_eq!(words.words().unwrap(), &[0, 0, 0, 0]);
    assert_eq!(words.transparent_key(), None);
    assert!(matches!(
        words.indexes(),
        Err(SurfaceError::WrongFormat { .. })
    ));
}

#[test]
fn word_surface_preserves_padded_rows_and_mutations() {
    let row0 = [word(1, 2, 3, 4), word(5, 6, 7, 8), word(9, 10, 11, 12)];
    let row1 = [
        word(13, 14, 15, 16),
        word(17, 18, 19, 20),
        word(21, 22, 23, 24),
    ];
    let pad = 0xdead_beef;
    let mut surface = Surface::from_words(
        SurfaceFormat::Rgba8,
        3,
        2,
        5,
        vec![
            row0[0], row0[1], row0[2], pad, pad, row1[0], row1[1], row1[2], pad, pad,
        ],
    )
    .unwrap();
    assert_eq!(surface.stride(), 5);
    assert_eq!(
        surface.words().unwrap(),
        &[
            row0[0], row0[1], row0[2], pad, pad, row1[0], row1[1], row1[2], pad, pad
        ]
    );
    assert_eq!(surface.word_row(0).unwrap(), &row0);
    assert_eq!(surface.word_row(1).unwrap(), &row1);
    for (y, row) in [row0, row1].into_iter().enumerate() {
        for (x, expected) in row.into_iter().enumerate() {
            assert_eq!(surface.get_word(x, y).unwrap(), expected);
        }
    }
    surface.word_row_mut(1).unwrap()[2] = word(30, 31, 32, 33);
    assert_eq!(surface.words().unwrap()[7], word(30, 31, 32, 33));
    surface.set_word(0, 0, word(40, 41, 42, 43)).unwrap();
    assert_eq!(surface.words().unwrap()[0], word(40, 41, 42, 43));
    assert_eq!(surface.words().unwrap()[3], pad);
    assert_eq!(surface.words().unwrap()[9], pad);
}

#[test]
fn word_surface_exports_rows_in_both_orders() {
    let row0 = [word(1, 2, 3, 4), word(5, 6, 7, 8), word(9, 10, 11, 12)];
    let mut surface = Surface::from_words(
        SurfaceFormat::Rgba8,
        3,
        2,
        5,
        vec![
            row0[0],
            row0[1],
            row0[2],
            0,
            0,
            word(13, 14, 15, 16),
            word(17, 18, 19, 20),
            word(21, 22, 23, 24),
            0,
            0,
        ],
    )
    .unwrap();
    surface.word_row_mut(1).unwrap()[2] = word(30, 31, 32, 33);
    surface.set_word(0, 0, word(40, 41, 42, 43)).unwrap();
    let expected_top_first: Vec<u8> = [
        word(40, 41, 42, 43),
        row0[1],
        row0[2],
        word(13, 14, 15, 16),
        word(17, 18, 19, 20),
        word(30, 31, 32, 33),
    ]
    .into_iter()
    .flat_map(|pixel| {
        let colour = Rgba::from_word(pixel);
        [colour.r, colour.g, colour.b, colour.a]
    })
    .collect();
    assert_eq!(
        surface.to_rgba8(RowOrder::TopFirst).unwrap(),
        expected_top_first
    );
    let bottom_first = surface.to_rgba8(RowOrder::BottomFirst).unwrap();
    assert_eq!(bottom_first.len(), 24);
    assert_eq!(
        &bottom_first[..12],
        &[13, 14, 15, 16, 17, 18, 19, 20, 30, 31, 32, 33]
    );
    assert_eq!(
        &bottom_first[12..],
        &[40, 41, 42, 43, 5, 6, 7, 8, 9, 10, 11, 12]
    );
}

#[test]
fn indexed_surface_round_trips_asymmetric_rows_through_the_palette() {
    let mut palette = Palette::new();
    palette.set_range(0, &[rgba(10, 20, 30, 40)]).unwrap();
    palette.set_range(1, &[rgba(50, 60, 70, 80)]).unwrap();
    palette.set_range(2, &[rgba(90, 100, 110, 120)]).unwrap();
    palette.set_range(3, &[rgba(130, 140, 150, 160)]).unwrap();
    palette.set_range(4, &[rgba(170, 180, 190, 200)]).unwrap();
    palette.set_range(5, &[rgba(210, 220, 230, 240)]).unwrap();
    let mut surface =
        Surface::from_indexes(3, 2, 5, vec![0, 1, 2, 99, 99, 3, 4, 5, 99, 99], palette).unwrap();

    assert_eq!(
        surface.indexes().unwrap(),
        &[0, 1, 2, 99, 99, 3, 4, 5, 99, 99]
    );
    assert_eq!(surface.index_row(0).unwrap(), &[0, 1, 2]);
    assert_eq!(surface.index_row(1).unwrap(), &[3, 4, 5]);
    assert_eq!(surface.get_index(2, 1).unwrap(), 5);
    assert_eq!(surface.color_at(0, 0).unwrap(), rgba(10, 20, 30, 40));
    assert_eq!(surface.color_at(2, 1).unwrap(), rgba(210, 220, 230, 240));

    surface.index_row_mut(0).unwrap()[1] = 4;
    assert_eq!(surface.indexes().unwrap()[1], 4);
    surface.set_index(0, 1, 2).unwrap();
    assert_eq!(surface.indexes().unwrap()[5], 2);
    assert_eq!(surface.indexes().unwrap()[3], 99);

    assert_eq!(
        surface.to_rgba8(RowOrder::TopFirst).unwrap(),
        vec![
            10, 20, 30, 40, 170, 180, 190, 200, 90, 100, 110, 120, 90, 100, 110, 120, 170, 180,
            190, 200, 210, 220, 230, 240
        ]
    );
    let bottom_first = surface.to_rgba8(RowOrder::BottomFirst).unwrap();
    assert_eq!(
        &bottom_first[..12],
        &[90, 100, 110, 120, 170, 180, 190, 200, 210, 220, 230, 240]
    );
}

#[test]
fn transparent_key_zero_differs_from_no_key() {
    let mut indexed = Surface::new(SurfaceFormat::Indexed8, 1, 1).unwrap();
    assert_eq!(indexed.transparent_key(), None);
    indexed
        .set_transparent_key(TransparentKey::Index(0))
        .unwrap();
    assert_eq!(indexed.transparent_key(), Some(TransparentKey::Index(0)));
    indexed.clear_transparent_key();
    assert_eq!(indexed.transparent_key(), None);

    let mut words = Surface::new(SurfaceFormat::Rgbx8, 1, 1).unwrap();
    assert_eq!(words.transparent_key(), None);
    words.set_transparent_key(TransparentKey::Word(0)).unwrap();
    assert_eq!(words.transparent_key(), Some(TransparentKey::Word(0)));
    words.clear_transparent_key();
    assert_eq!(words.transparent_key(), None);
}

#[test]
fn setting_a_key_of_the_wrong_kind_is_an_error_and_keeps_the_old_key() {
    let mut indexed = Surface::new(SurfaceFormat::Indexed8, 1, 1).unwrap();
    indexed
        .set_transparent_key(TransparentKey::Index(7))
        .unwrap();
    assert_eq!(
        indexed.set_transparent_key(TransparentKey::Word(0x0102_0304)),
        Err(SurfaceError::WrongKeyKind {
            format: SurfaceFormat::Indexed8,
            key: TransparentKey::Word(0x0102_0304),
        })
    );
    assert_eq!(indexed.transparent_key(), Some(TransparentKey::Index(7)));

    let mut words = Surface::new(SurfaceFormat::Rgba8, 1, 1).unwrap();
    assert_eq!(
        words.set_transparent_key(TransparentKey::Index(3)),
        Err(SurfaceError::WrongKeyKind {
            format: SurfaceFormat::Rgba8,
            key: TransparentKey::Index(3),
        })
    );
    assert_eq!(words.transparent_key(), None);
}

#[test]
fn transparent_key_does_not_change_packed_bytes() {
    let mut surface = Surface::new(SurfaceFormat::Rgbx8, 2, 1).unwrap();
    surface.set_word(0, 0, word(1, 2, 3, 0)).unwrap();
    surface.set_word(1, 0, word(4, 5, 6, 0)).unwrap();
    let before = surface.to_rgba8(RowOrder::TopFirst).unwrap();
    surface
        .set_transparent_key(TransparentKey::Word(word(1, 2, 3, 0)))
        .unwrap();
    assert_eq!(surface.to_rgba8(RowOrder::TopFirst).unwrap(), before);
    assert_eq!(before, vec![1, 2, 3, 255, 4, 5, 6, 255]);
}

#[test]
fn palette_edits_change_resolved_colours_but_not_indexes_or_snapshots() {
    let mut surface = Surface::from_indexes(2, 1, 2, vec![7, 9], Palette::new()).unwrap();
    surface
        .palette_mut()
        .unwrap()
        .set_range(7, &[rgba(1, 2, 3, 4)])
        .unwrap();
    surface
        .palette_mut()
        .unwrap()
        .set_range(9, &[rgba(5, 6, 7, 8)])
        .unwrap();
    assert_eq!(surface.color_at(0, 0).unwrap(), rgba(1, 2, 3, 4));
    assert_eq!(surface.color_at(1, 0).unwrap(), rgba(5, 6, 7, 8));

    let snapshot = surface.palette_snapshot().unwrap();
    surface
        .palette_mut()
        .unwrap()
        .set_range(7, &[rgba(9, 9, 9, 9)])
        .unwrap();
    assert_eq!(surface.color_at(0, 0).unwrap(), rgba(9, 9, 9, 9));
    assert_eq!(snapshot.get(7), rgba(1, 2, 3, 4));
    assert_eq!(surface.indexes().unwrap(), &[7, 9]);
}

#[test]
fn palette_range_covers_entries_zero_and_255_and_rejects_ranges_past_255() {
    let mut palette = Palette::new();
    palette.set_range(0, &[rgba(1, 1, 1, 1)]).unwrap();
    palette.set_range(255, &[rgba(2, 2, 2, 2)]).unwrap();
    assert_eq!(palette.get(0), rgba(1, 1, 1, 1));
    assert_eq!(palette.get(255), rgba(2, 2, 2, 2));

    let before = palette.clone();
    assert_eq!(
        palette.set_range(254, &[rgba(3, 3, 3, 3), rgba(4, 4, 4, 4), rgba(5, 5, 5, 5)]),
        Err(SurfaceError::PaletteRange { first: 254, len: 3 })
    );
    assert_eq!(palette, before);
    assert_eq!(
        palette.set_range(255, &[rgba(3, 3, 3, 3), rgba(4, 4, 4, 4)]),
        Err(SurfaceError::PaletteRange { first: 255, len: 2 })
    );
    assert_eq!(palette, before);
    assert_eq!(
        palette.set_range(256, &[rgba(3, 3, 3, 3)]),
        Err(SurfaceError::PaletteRange { first: 256, len: 1 })
    );
    assert_eq!(palette, before);
}

#[test]
fn rgbx_low_byte_is_padding_and_rgba_low_byte_is_alpha() {
    let mut rgbx = Surface::new(SurfaceFormat::Rgbx8, 1, 1).unwrap();
    rgbx.set_word(0, 0, 0x1122_3300).unwrap();
    assert_eq!(rgbx.get_word(0, 0).unwrap(), 0x1122_3300);
    assert_eq!(rgbx.color_at(0, 0).unwrap(), rgba(0x11, 0x22, 0x33, 255));
    assert_eq!(
        rgbx.to_rgba8(RowOrder::TopFirst).unwrap(),
        vec![0x11, 0x22, 0x33, 255]
    );

    let mut rgba_surface = Surface::new(SurfaceFormat::Rgba8, 1, 1).unwrap();
    rgba_surface.set_word(0, 0, 0x1122_3300).unwrap();
    assert_eq!(
        rgba_surface.color_at(0, 0).unwrap(),
        rgba(0x11, 0x22, 0x33, 0)
    );
    assert_eq!(
        rgba_surface.to_rgba8(RowOrder::TopFirst).unwrap(),
        vec![0x11, 0x22, 0x33, 0]
    );
}

#[test]
fn every_surface_error_variant_is_produced() {
    assert_eq!(
        Surface::with_stride(SurfaceFormat::Rgba8, usize::MAX, 2, usize::MAX),
        Err(SurfaceError::SizeOverflow)
    );
    assert_eq!(
        Surface::with_stride(SurfaceFormat::Indexed8, 3, 2, 2),
        Err(SurfaceError::StrideTooSmall {
            stride: 2,
            width: 3
        })
    );
    assert_eq!(
        Surface::from_words(SurfaceFormat::Rgba8, 2, 2, 2, vec![0, 0, 0]),
        Err(SurfaceError::LengthMismatch {
            expected: 4,
            actual: 3
        })
    );
    assert_eq!(
        Surface::from_indexes(2, 2, 2, vec![0], Palette::new()),
        Err(SurfaceError::LengthMismatch {
            expected: 4,
            actual: 1
        })
    );
}

#[test]
fn surface_access_and_palette_errors_are_reported() {
    let surface = Surface::new(SurfaceFormat::Rgba8, 2, 2).unwrap();
    assert_eq!(
        surface.get_word(2, 0),
        Err(SurfaceError::OutOfBounds {
            x: 2,
            y: 0,
            width: 2,
            height: 2
        })
    );
    assert_eq!(
        surface.word_row(2),
        Err(SurfaceError::OutOfBounds {
            x: 0,
            y: 2,
            width: 2,
            height: 2
        })
    );
    assert!(matches!(
        surface.get_index(0, 0),
        Err(SurfaceError::WrongFormat { .. })
    ));
    assert!(matches!(
        surface.palette(),
        Err(SurfaceError::WrongFormat { .. })
    ));
    assert!(matches!(
        surface.palette_snapshot(),
        Err(SurfaceError::WrongFormat { .. })
    ));

    let mut indexed = Surface::new(SurfaceFormat::Indexed8, 1, 1).unwrap();
    assert!(matches!(
        indexed.words(),
        Err(SurfaceError::WrongFormat { .. })
    ));
    assert_eq!(
        Surface::from_words(SurfaceFormat::Indexed8, 1, 1, 1, vec![0]),
        Err(SurfaceError::WrongFormat {
            expected: "32-bit word storage",
            actual: SurfaceFormat::Indexed8
        })
    );
    assert!(matches!(
        indexed.set_transparent_key(TransparentKey::Word(1)),
        Err(SurfaceError::WrongKeyKind { .. })
    ));
    assert_eq!(
        Palette::new().set_range(255, &[rgba(1, 2, 3, 4), rgba(5, 6, 7, 8)]),
        Err(SurfaceError::PaletteRange { first: 255, len: 2 })
    );
}

#[test]
fn zero_size_surfaces_have_empty_storage() {
    let indexed = Surface::new(SurfaceFormat::Indexed8, 0, 0).unwrap();
    assert_eq!(indexed.stride(), 0);
    assert_eq!(indexed.indexes().unwrap(), &[] as &[u8]);
    assert_eq!(
        indexed.to_rgba8(RowOrder::TopFirst).unwrap(),
        Vec::<u8>::new()
    );
    assert_eq!(
        indexed.to_rgba8(RowOrder::BottomFirst).unwrap(),
        Vec::<u8>::new()
    );

    let flat = Surface::new(SurfaceFormat::Rgba8, 0, 3).unwrap();
    assert_eq!(flat.stride(), 0);
    assert_eq!(flat.words().unwrap(), &[] as &[u32]);
    assert_eq!(flat.word_row(0).unwrap(), &[] as &[u32]);
    assert_eq!(
        flat.word_row(3),
        Err(SurfaceError::OutOfBounds {
            x: 0,
            y: 3,
            width: 0,
            height: 3
        })
    );
    assert_eq!(
        flat.get_word(0, 0),
        Err(SurfaceError::OutOfBounds {
            x: 0,
            y: 0,
            width: 0,
            height: 3
        })
    );

    let padded = Surface::with_stride(SurfaceFormat::Rgba8, 0, 2, 5).unwrap();
    assert_eq!(padded.words().unwrap(), &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(padded.word_row(1).unwrap(), &[] as &[u32]);

    let from_words = Surface::from_words(SurfaceFormat::Rgba8, 0, 0, 0, Vec::new()).unwrap();
    assert_eq!(from_words.words().unwrap(), &[] as &[u32]);
    let from_indexes = Surface::from_indexes(0, 0, 0, Vec::new(), Palette::new()).unwrap();
    assert_eq!(from_indexes.indexes().unwrap(), &[] as &[u8]);
}
