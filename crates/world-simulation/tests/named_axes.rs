#[test]
fn opposing_duplicate_names_choose_magnitude_then_lowest_id() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for id in [10, 11] {
        world
            .register_input_axis(AxisId(id), axis("move", 1, 2))
            .unwrap();
    }
    event(&mut world, 0, InputAction::Axis(AxisId(10), -0.25));
    event(&mut world, 0, InputAction::Axis(AxisId(11), 0.75));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", true),
        Ok(0.75)
    );
    event(&mut world, 11, InputAction::Axis(AxisId(10), -0.75));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", true),
        Ok(-0.75)
    );
}

#[test]
fn axis_registry_capacity_and_replacement_preserve_existing_entries() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for id in 0..256 {
        world
            .register_input_axis(AxisId(id), axis(&format!("axis{id}"), 1, 2))
            .unwrap();
    }
    assert!(
        world
            .register_input_axis(AxisId(256), axis("overflow", 1, 2))
            .is_err()
    );
    world
        .register_input_axis(AxisId(10), axis("replacement", 3, 4))
        .unwrap();
    assert_eq!(world.input_axis_id("replacement"), Ok(AxisId(10)));
    assert!(world.input_axis_id("axis10").is_err());
    assert_eq!(world.input_axis_id("axis255"), Ok(AxisId(255)));
    event(&mut world, 0, InputAction::Key(KeyCode(4), true));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "replacement", true),
        Ok(1.0)
    );
}

use worldrunner_world_simulation::{
    Advance, AxisBinding, AxisId, InputAction, InputAxis, InputEvent, InputPhase, KeyCode,
    TimeSpan, World, WorldError, WorldSettings,
};

fn axis(name: &str, negative: u16, positive: u16) -> InputAxis {
    InputAxis {
        name: name.into(),
        binding: AxisBinding {
            negative: vec![KeyCode(negative)],
            positive: vec![KeyCode(positive)],
            invert: false,
        },
        gravity: 2.0,
        sensitivity: 2.0,
        dead: 0.001,
        snap: true,
    }
}
fn frame_of(world: &mut World, elapsed: TimeSpan) {
    assert!(matches!(
        world.advance(elapsed).unwrap(),
        Advance::Complete(_)
    ));
}
fn frame(world: &mut World) {
    frame_of(world, TimeSpan::new(1, 100).unwrap());
}
fn event_at(world: &mut World, timestamp: TimeSpan, action: InputAction) {
    world
        .push_input(&[InputEvent { timestamp, action }])
        .unwrap();
}
fn event(world: &mut World, tick: u64, action: InputAction) {
    event_at(world, TimeSpan::new(tick, 1000).unwrap(), action);
}
/// A world whose fixed step is `step`, so a frame that long projects each view once over `step`.
fn stepped(step: TimeSpan, sensitivity: f32, gravity: f32) -> World {
    let mut world = World::new(WorldSettings::default()).unwrap();
    world.configure_fixed_step(step, 1).unwrap();
    let mut config = axis("move", 1, 2);
    config.sensitivity = sensitivity;
    config.gravity = gravity;
    world.register_input_axis(AxisId(10), config).unwrap();
    world
}
fn assert_smoothed(world: &World, phase: InputPhase, expected: f32) {
    let value = world.input_axis(phase, "move", false).unwrap();
    assert!(
        (value - expected).abs() < 1e-6,
        "{phase:?}: {value}, expected {expected}"
    );
}
fn quarter_nanosecond_sensitivity(phase: InputPhase) {
    let step = TimeSpan::new(1, 4_000_000_000).unwrap();
    let mut world = stepped(step, 5e8, 0.0);
    event_at(
        &mut world,
        TimeSpan::ZERO,
        InputAction::Key(KeyCode(2), true),
    );
    frame_of(&mut world, step);
    assert_smoothed(&world, phase, 0.125);
}
fn fractional_nanosecond_gravity(phase: InputPhase) {
    let step = TimeSpan::new(1, 800_000_000).unwrap();
    let mut world = stepped(step, 1e10, 5e7);
    event_at(
        &mut world,
        TimeSpan::ZERO,
        InputAction::Key(KeyCode(2), true),
    );
    frame_of(&mut world, step);
    assert_smoothed(&world, phase, 1.0);
    let release = TimeSpan::new(1, 400_000_000).unwrap();
    event_at(&mut world, release, InputAction::Key(KeyCode(2), false));
    frame_of(&mut world, step);
    assert_smoothed(&world, phase, 0.9375);
}

#[test]
fn fixed_sensitivity_applies_over_a_quarter_nanosecond() {
    quarter_nanosecond_sensitivity(InputPhase::Fixed);
}

#[test]
fn dynamic_sensitivity_applies_over_a_quarter_nanosecond() {
    quarter_nanosecond_sensitivity(InputPhase::Dynamic);
}

#[test]
fn fixed_gravity_keeps_the_fraction_of_a_nanosecond() {
    fractional_nanosecond_gravity(InputPhase::Fixed);
}

#[test]
fn dynamic_gravity_keeps_the_fraction_of_a_nanosecond() {
    fractional_nanosecond_gravity(InputPhase::Dynamic);
}

#[test]
fn whole_nanosecond_intervals_smooth_both_views() {
    let step = TimeSpan::from_nanos(1).unwrap();
    let mut world = stepped(step, 1.25e8, 5e7);
    event_at(
        &mut world,
        TimeSpan::ZERO,
        InputAction::Key(KeyCode(2), true),
    );
    frame_of(&mut world, step);
    for phase in [InputPhase::Fixed, InputPhase::Dynamic] {
        assert_smoothed(&world, phase, 0.125);
    }
    let release = TimeSpan::from_nanos(2).unwrap();
    event_at(&mut world, release, InputAction::Key(KeyCode(2), false));
    frame_of(&mut world, step);
    for phase in [InputPhase::Fixed, InputPhase::Dynamic] {
        assert_smoothed(&world, phase, 0.075);
    }
}

#[test]
fn independent_names_raw_smoothing_alternates_and_focus() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut first = axis("first", 1, 2);
    first.binding.positive.push(KeyCode(5));
    world.register_input_axis(AxisId(10), first).unwrap();
    world
        .register_input_axis(AxisId(11), axis("second", 3, 4))
        .unwrap();
    event(&mut world, 0, InputAction::Key(KeyCode(5), true));
    event(&mut world, 0, InputAction::Key(KeyCode(3), true));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "first", true),
        Ok(1.0)
    );
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "second", true),
        Ok(-1.0)
    );
    assert!(
        (world
            .input_axis(InputPhase::Dynamic, "first", false)
            .unwrap()
            - 0.02)
            .abs()
            < 1e-6
    );
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "missing", true),
        Err(WorldError::InvalidInput)
    );
    event(&mut world, 11, InputAction::Focus(false));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "first", false),
        Ok(0.0)
    );
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "second", true),
        Ok(0.0)
    );
    assert_eq!(world.input_axis(InputPhase::Fixed, "first", false), Ok(0.0));
}

#[test]
fn snap_gravity_invert_dead_zone_and_duplicate_names() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut config = axis("move", 1, 2);
    config.binding.invert = true;
    world
        .register_input_axis(AxisId(10), config.clone())
        .unwrap();
    event(&mut world, 0, InputAction::Key(KeyCode(2), true));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", true),
        Ok(-1.0)
    );
    event(&mut world, 11, InputAction::Key(KeyCode(2), false));
    event(&mut world, 11, InputAction::Key(KeyCode(1), true));
    frame(&mut world);
    assert!(
        (world
            .input_axis(InputPhase::Dynamic, "move", false)
            .unwrap()
            - 0.02)
            .abs()
            < 1e-6
    );
    event(&mut world, 21, InputAction::Key(KeyCode(1), false));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", false),
        Ok(0.0)
    );
    world
        .register_input_axis(AxisId(11), axis("move", 3, 4))
        .unwrap();
    event(&mut world, 31, InputAction::Axis(AxisId(11), 0.0001));
    frame(&mut world);
    assert_eq!(world.input_axis(InputPhase::Dynamic, "move", true), Ok(0.0));
    event(&mut world, 41, InputAction::Axis(AxisId(11), 0.75));
    frame(&mut world);
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", true),
        Ok(0.75)
    );
    config.gravity = f32::NAN;
    assert!(world.register_input_axis(AxisId(10), config).is_err());
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", true),
        Ok(0.75)
    );
}

#[test]
fn reads_are_stable_and_fixed_dynamic_smoothing_is_independent() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    world
        .register_input_axis(AxisId(10), axis("move", 1, 2))
        .unwrap();
    event(&mut world, 0, InputAction::Key(KeyCode(2), true));
    frame(&mut world);
    let first = world
        .input_axis(InputPhase::Dynamic, "move", false)
        .unwrap();
    assert_eq!(
        world.input_axis(InputPhase::Dynamic, "move", false),
        Ok(first)
    );
    assert_eq!(world.input_axis(InputPhase::Fixed, "move", false), Ok(0.0));
    frame(&mut world);
    let fixed = world.input_axis(InputPhase::Fixed, "move", false).unwrap();
    let dynamic = world
        .input_axis(InputPhase::Dynamic, "move", false)
        .unwrap();
    assert!((fixed - 0.04).abs() < 1e-6);
    assert!((dynamic - fixed).abs() < 1e-6);
}
