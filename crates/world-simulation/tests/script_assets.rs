use worldrunner_world_simulation::{
    Advance, CallbackOutcome, CallbackTicket, ScriptMessage, TimeSpan, WaitCondition, World,
    WorldError, WorldSettings,
};

fn drain(world: &mut World, mut work: Advance) -> Vec<(u64, ScriptMessage)> {
    let mut calls = Vec::new();
    while let Advance::AssetCallback(callback) = work {
        calls.push((callback.identity, callback.message));
        work = world
            .resume(callback.ticket, CallbackOutcome::Returned)
            .unwrap();
    }
    assert!(matches!(
        work,
        Advance::LifecycleComplete | Advance::Complete(_)
    ));
    calls
}
/// Activates a new asset and returns its suspended `Awake`: the ticket, and the work to drain.
fn activate(world: &mut World, identity: u64) -> (CallbackTicket, Advance) {
    world.create_script_asset(identity).unwrap();
    let work = world.activate_script_asset(identity).unwrap();
    let Advance::AssetCallback(callback) = &work else {
        panic!("activation must suspend on Awake")
    };
    assert_eq!(
        (callback.identity, callback.message),
        (identity, ScriptMessage::Awake)
    );
    (callback.ticket, work)
}
fn assert_refused(world: &mut World, ticket: CallbackTicket, outcome: CallbackOutcome) {
    assert_eq!(
        world.resume(ticket, outcome),
        Err(WorldError::WrongCallback)
    );
}
#[test]
fn a_ticket_from_another_world_leaves_the_pending_callback_in_place() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut other = World::new(WorldSettings::default()).unwrap();
    let (_, own) = activate(&mut world, 1);
    let (foreign, _) = activate(&mut other, 1);
    assert_refused(&mut world, foreign, CallbackOutcome::Returned);
    assert_eq!(
        drain(&mut world, own),
        [(1, ScriptMessage::Awake), (1, ScriptMessage::OnEnable)]
    );
}
#[test]
fn a_stale_ticket_leaves_the_next_callback_in_place() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let (awake, _) = activate(&mut world, 1);
    let next = world.resume(awake, CallbackOutcome::Returned).unwrap();
    assert_refused(&mut world, awake, CallbackOutcome::Returned);
    assert_eq!(drain(&mut world, next), [(1, ScriptMessage::OnEnable)]);
    assert_refused(&mut world, awake, CallbackOutcome::Returned);
}
#[test]
fn a_parent_cannot_resume_while_its_child_is_active() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let (parent, parent_work) = activate(&mut world, 1);
    let (_, child_work) = activate(&mut world, 2);
    assert_refused(&mut world, parent, CallbackOutcome::Returned);
    assert_eq!(
        drain(&mut world, child_work),
        [(2, ScriptMessage::Awake), (2, ScriptMessage::OnEnable)]
    );
    assert_eq!(
        drain(&mut world, parent_work),
        [(1, ScriptMessage::Awake), (1, ScriptMessage::OnEnable)]
    );
}
#[test]
fn an_asset_callback_cannot_yield() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let (awake, work) = activate(&mut world, 1);
    assert_refused(
        &mut world,
        awake,
        CallbackOutcome::Yielded(WaitCondition::NextFrame),
    );
    assert_eq!(
        drain(&mut world, work),
        [(1, ScriptMessage::Awake), (1, ScriptMessage::OnEnable)]
    );
}
#[test]
fn standalone_asset_lifetime_does_not_allocate_scene_storage() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    world.create_script_asset(1).unwrap();
    assert!(world.create_script_asset(1).is_err());
    assert_eq!(world.storage_counts(), (0, 0));
    let work = world.activate_script_asset(1).unwrap();
    assert_eq!(
        drain(&mut world, work),
        [(1, ScriptMessage::Awake), (1, ScriptMessage::OnEnable)]
    );
    world.destroy_script_asset(1).unwrap();
    world.destroy_script_asset(1).unwrap();
    let work = world.advance(TimeSpan::ZERO).unwrap();
    assert_eq!(
        drain(&mut world, work),
        [(1, ScriptMessage::OnDisable), (1, ScriptMessage::OnDestroy)]
    );
    assert!(!world.script_asset_alive(1));
}
#[test]
fn nested_asset_creation_preserves_the_parent_ticket() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    world.create_script_asset(1).unwrap();
    let Advance::AssetCallback(parent) = world.activate_script_asset(1).unwrap() else {
        panic!()
    };
    world.create_script_asset(2).unwrap();
    let child = world.activate_script_asset(2).unwrap();
    assert_eq!(drain(&mut world, child).len(), 2);
    let parent = world
        .resume(parent.ticket, CallbackOutcome::Returned)
        .unwrap();
    assert_eq!(drain(&mut world, parent), [(1, ScriptMessage::OnEnable)]);
}
