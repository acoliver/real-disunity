//! A wait that was woken and has not run yet saves and restores with its pending values (#481).
//!
//! A host can wake a thread with a message, then save before the next advance: the thread holds
//! the values it will resume with but has not consumed them. The save keeps them in the snapshot
//! graph, so the restored waiter resumes exactly once, with its values in order, nil positions
//! and shared table identity intact, and in the same order as an uninterrupted run. A woken
//! waiter the persistence mask drops does not block the save of the threads the mask keeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use worldrunner_script::{
    FlagNatives, GameScripts, LuaSnapshot, ResumeValue, SaveOptions, SchedulerNames,
    SchedulerPolicy, ScriptConfig, WaitKind,
};

const PERSIST: i64 = 1;
const GRANTS: [&str; 10] = [
    "Spawn", "Sleep", "Wakeup", "Kill", "Current", "now", "WaitMsg", "WakeRaw", "SetFlags",
    "Unlinks",
];

/// `Msg` and `Timer` wait in `WaitMsg` on the default clock; both carry the persisted flag.
/// `Other` waits too but carries no flag, so the game's mask drops it.
const GAME: &str = r#"
Log = {}
Shared = { n = 7 }
function Note(s) Log[#Log + 1] = s .. "@" .. now() end
function MsgWaiter()
    local a, b, c = WaitMsg(50)
    Note(tostring(a) .. "/" .. tostring(b) .. "/" .. tostring(c and c.n))
    Note("shared=" .. tostring(c == Shared))
    Sleep(10)
    Note("msg after")
end
function TimerWaiter()
    local v = WaitMsg(30)
    Note("timer " .. tostring(v))
end
function OtherWaiter()
    local v = WaitMsg(100)
    Note("other " .. tostring(v))
end
"#;

fn game(unlinks: &Arc<AtomicUsize>) -> GameScripts {
    let policy = SchedulerPolicy {
        waits: vec![WaitKind {
            native: "WaitMsg".into(),
            timeout_value: ResumeValue::Boolean(false),
            on_resume: Some("Unlink".into()),
        }],
        wake: Some("WakeRaw".into()),
        thread_flags: Some(FlagNatives {
            get: None,
            set: Some("SetFlags".into()),
            has: None,
        }),
        ..SchedulerPolicy::default()
    };
    let mut scripts = GameScripts::new(ScriptConfig::default()).unwrap();
    let count = Arc::clone(unlinks);
    scripts
        .register_native("Unlink", move |_, _thread: mlua::Thread| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    let seen = Arc::clone(unlinks);
    scripts
        .register_native("Unlinks", move |_, ()| Ok(seen.load(Ordering::SeqCst)))
        .unwrap();
    scripts
        .register_scheduler(
            &SchedulerNames {
                spawn: "Spawn".into(),
                sleep: "Sleep".into(),
                wakeup: "Wakeup".into(),
                kill: "Kill".into(),
                current: "Current".into(),
                now: "now".into(),
            },
            &policy,
        )
        .unwrap();
    scripts.add_source("game", &GRANTS).unwrap();
    scripts.run("game", "game.lua", GAME.as_bytes()).unwrap();
    scripts
}

fn log(scripts: &mut GameScripts) -> Vec<String> {
    let value = scripts.eval_json("game", "return Log").unwrap();
    serde_json::from_value(value).unwrap_or_default()
}

fn round_trip(snapshot: &LuaSnapshot) -> LuaSnapshot {
    serde_json::from_str(&serde_json::to_string(snapshot).unwrap()).unwrap()
}

fn persisted() -> SaveOptions {
    SaveOptions {
        persisted: Some(PERSIST),
    }
}

/// The threads, started at game time 0 by the first advance, parked: `Timer` times out at 30,
/// `Msg` at 50, `Other` (when started) at 100. The clock is then at 5. Then the host wakes `Msg` with a string, a nil and the shared table, and
/// `Other` with a number, outside any running thread. Nothing has resumed yet.
fn woken(with_other: bool) -> (GameScripts, Arc<AtomicUsize>) {
    let unlinks = Arc::new(AtomicUsize::new(0));
    let mut scripts = game(&unlinks);
    let other = if with_other {
        "Other = Spawn(OtherWaiter)"
    } else {
        ""
    };
    let start = format!(
        "Msg = Spawn(MsgWaiter) SetFlags(Msg, {PERSIST})
         Timer = Spawn(TimerWaiter) SetFlags(Timer, {PERSIST})
         {other}"
    );
    scripts.run("game", "start.lua", start.as_bytes()).unwrap();
    assert!(scripts.advance(5).unwrap().is_empty());
    let wake = if with_other {
        "return {WakeRaw(Msg, 'text', nil, Shared), WakeRaw(Other, 9)}"
    } else {
        "return {WakeRaw(Msg, 'text', nil, Shared)}"
    };
    let woke = scripts.eval_json("game", wake).unwrap();
    assert!(
        woke.as_array()
            .unwrap()
            .iter()
            .all(|w| *w == serde_json::json!(true)),
        "{woke}"
    );
    assert!(log(&mut scripts).is_empty(), "nothing has resumed yet");
    assert_eq!(unlinks.load(Ordering::SeqCst), 0);
    (scripts, unlinks)
}

/// What the uninterrupted run logs over 60 ms: `Msg` resumes first, at the time it was woken,
/// with its three values, and the shared table is the root's table; `Timer` times out at 30.
const RESUMED: [&str; 4] = [
    "text/nil/7@5",
    "shared=true@5",
    "msg after@15",
    "timer false@30",
];

#[test]
fn a_woken_wait_saves_and_restores_with_its_pending_values() {
    let (mut plain, plain_unlinks) = woken(false);
    assert!(plain.advance(60).unwrap().is_empty());
    assert_eq!(log(&mut plain), RESUMED, "the uninterrupted run");
    assert_eq!(plain_unlinks.load(Ordering::SeqCst), 2);

    let (saved, _) = woken(false);
    let snapshot = round_trip(&saved.save(&["Shared", "Log"], &[], &persisted()).unwrap());
    let unlinks = Arc::new(AtomicUsize::new(0));
    let mut restored = game(&unlinks);
    restored.restore(&snapshot, &[]).unwrap();
    assert_eq!(restored.now().unwrap(), 5);
    assert!(log(&mut restored).is_empty(), "restoring runs no game code");
    assert!(restored.advance(60).unwrap().is_empty());
    assert_eq!(log(&mut restored), RESUMED);
    assert_eq!(
        unlinks.load(Ordering::SeqCst),
        2,
        "each wait resumed exactly once"
    );
}

#[test]
fn a_restored_woken_wait_stays_due_while_its_clock_is_paused() {
    let (saved, _) = woken(false);
    let snapshot = round_trip(&saved.save(&["Shared", "Log"], &[], &persisted()).unwrap());
    let unlinks = Arc::new(AtomicUsize::new(0));
    let mut restored = game(&unlinks);
    restored.restore(&snapshot, &[]).unwrap();
    restored.pause_clock("game", 1).unwrap();
    assert!(restored.advance(100).unwrap().is_empty());
    assert!(log(&mut restored).is_empty(), "a paused clock runs nothing");
    restored.resume_clock("game", 1).unwrap();
    assert!(restored.advance(60).unwrap().is_empty());
    assert_eq!(log(&mut restored), RESUMED);
}

#[test]
fn a_woken_waiter_the_mask_drops_does_not_block_the_save() {
    let (saved, _) = woken(true);
    let snapshot = round_trip(&saved.save(&["Shared", "Log"], &[], &persisted()).unwrap());
    assert_eq!(snapshot.threads.len(), 2, "Other is not saved");
    let unlinks = Arc::new(AtomicUsize::new(0));
    let mut restored = game(&unlinks);
    restored.restore(&snapshot, &[]).unwrap();
    assert!(restored.advance(60).unwrap().is_empty());
    assert_eq!(log(&mut restored), RESUMED);
}

#[test]
fn a_save_of_every_thread_still_refuses_threads_in_waits() {
    let (saved, _) = woken(false);
    let error = saved
        .save(&["Shared"], &[], &SaveOptions::default())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("without choosing the persisted threads"),
        "{error}"
    );
}
