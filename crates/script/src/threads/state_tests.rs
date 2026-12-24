use mlua::{Lua, MultiValue, Thread};

use super::{Scheduler, id};
use crate::error::ScriptError;

fn damaged_scheduler(wait: Option<usize>) -> (Lua, Scheduler, Thread, (u64, u64)) {
    let lua = Lua::new();
    let thread = lua
        .create_thread(lua.load("coroutine.yield()").into_function().unwrap())
        .unwrap();
    let mut scheduler = Scheduler::default();
    let mut waiting = scheduler.waiting(thread.clone(), MultiValue::new(), 0);
    waiting.wait = wait;
    scheduler.schedule(waiting, 25);
    let key = scheduler.keys[&id(&thread)].1;
    scheduler.clocks[0].queue.remove(&key);
    (lua, scheduler, thread, key)
}

fn assert_missing_queue_entry(result: Result<bool, ScriptError>, clock: usize, wake: u64) {
    let error = result.expect_err("the key names a missing queue entry");
    assert_eq!(
        error.to_string(),
        format!("scheduler index names a missing queue entry at clock {clock}, wake time {wake}")
    );
    assert!(matches!(
        error,
        ScriptError::SchedulerIndexMissing {
            clock: found_clock,
            wake: found_wake
        } if found_clock == clock && found_wake == wake
    ));
}

#[test]
fn wake_without_values_reports_a_damaged_index() {
    let (_lua, mut scheduler, thread, _) = damaged_scheduler(None);
    assert_missing_queue_entry(scheduler.wake(&thread, None), 0, 25);
    assert!(scheduler.keys.contains_key(&id(&thread)));
}

#[test]
fn wake_with_values_reports_a_damaged_index() {
    let (_lua, mut scheduler, thread, _) = damaged_scheduler(Some(0));
    assert_missing_queue_entry(scheduler.wake(&thread, Some(MultiValue::new())), 0, 25);
    assert!(scheduler.keys.contains_key(&id(&thread)));
}

#[test]
fn wake_kind_reports_a_damaged_index() {
    let (_lua, mut scheduler, thread, _) = damaged_scheduler(Some(0));
    assert_missing_queue_entry(scheduler.wake_kind(&thread, 0, MultiValue::new()), 0, 25);
    assert!(scheduler.keys.contains_key(&id(&thread)));
}

#[test]
fn remove_reports_a_damaged_index() {
    let (_lua, mut scheduler, thread, _) = damaged_scheduler(None);
    assert_missing_queue_entry(scheduler.remove(&thread), 0, 25);
    assert!(scheduler.keys.contains_key(&id(&thread)));
}

#[test]
fn waking_or_removing_a_thread_without_a_key_returns_false() {
    let lua = Lua::new();
    let thread = lua
        .create_thread(lua.load("coroutine.yield()").into_function().unwrap())
        .unwrap();
    let mut scheduler = Scheduler::default();
    assert_eq!(scheduler.wake(&thread, None).unwrap(), false);
    assert_eq!(
        scheduler.wake(&thread, Some(MultiValue::new())).unwrap(),
        false
    );
    assert_eq!(
        scheduler.wake_kind(&thread, 0, MultiValue::new()).unwrap(),
        false
    );
    assert_eq!(scheduler.remove(&thread).unwrap(), false);
}
