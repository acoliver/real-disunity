use super::*;

/// The refusal of one batch of record updates, each `(first, count, fill, length)`.
fn refusal(objects: &PreparedObjects, updates: &[(u32, u32, u8, usize)]) -> GameProgramError {
    let updates: Vec<_> = updates
        .iter()
        .map(
            |&(first, count, fill, length)| GameMaterialInputUpdate::InstanceRecords {
                first,
                count,
                bytes: Arc::from(vec![fill; length]),
            },
        )
        .collect();
    objects
        .update_game_material_inputs(0, &updates)
        .unwrap_err()
}

/// The refusal of a range that ends past the four records `input_program` installs.
fn past_the_records(first: u32, count: u32) -> GameProgramError {
    GameProgramError::InstanceRange {
        format: 0,
        first,
        count,
        last: first + count,
        installed: 4,
    }
}

#[test]
fn declared_instance_range_update_out_of_bounds_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    install_input_program(&mut objects, &device, &census);
    objects.authority().wait_submitted().unwrap();
    let before = census.snapshot();
    let pixels_before = read_buffer(
        objects.authority(),
        &device,
        &objects.declared_instance_buffer(0),
    );
    let error = refusal(&objects, &[(3, 2, 0, 32)]);
    assert_eq!(
        error.to_string(),
        "game material input update for declared format 0 rewrites records 3..5, \
         beyond the 4 records the installed program holds"
    );
    assert_eq!(error, past_the_records(3, 2));
    let short = GameProgramError::InstanceSize {
        format: 0,
        first: 0,
        count: 2,
        last: 2,
        stride: 16,
        expected: 32,
        got: 16,
    };
    assert_eq!(refusal(&objects, &[(0, 2, 0, 16)]), short);
    let batch = [(0, 1, 0xEE, 16), (9, 1, 0, 16)];
    assert_eq!(refusal(&objects, &batch), past_the_records(9, 1));
    objects.authority().wait_submitted().unwrap();
    assert_eq!(census.snapshot(), before, "refusals count nothing");
    assert_eq!(
        read_buffer(
            objects.authority(),
            &device,
            &objects.declared_instance_buffer(0)
        ),
        pixels_before,
        "refusals change nothing, including the valid member of a batch"
    );
}
