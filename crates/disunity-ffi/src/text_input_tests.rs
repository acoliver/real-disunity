//! Committed window text and IME preedit through the native input queue: pushed as UTF-8 with a kind, read back
//! per phase as the frame's committed text and current preedit.
use crate::{abi::*, input::disunity_input_push, input_text::*, scheduling::*};

const ENABLED: u32 = 0;
const COMMIT: u32 = 2;
const CANCEL: u32 = 3;

fn focused_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    assert_eq!(disunity_input_push(world, 0, 1, 2, 0, 1.0).code, 0);
    world
}

fn length(text: &str) -> u32 {
    u32::try_from(text.len()).expect("test text fits u32")
}

fn push(world: u64, millis: u64, kind: u32, text: &str) -> i32 {
    unsafe { disunity_input_text_push(world, millis, 1000, kind, text.as_ptr(), length(text)).code }
}

fn preedit(world: u64, millis: u64, text: &str, cursor: Option<[u32; 2]>) -> i32 {
    let cursor = cursor
        .as_ref()
        .map_or(std::ptr::null(), |pair| pair.as_ptr());
    unsafe {
        disunity_input_preedit_push(world, millis, 1000, text.as_ptr(), length(text), cursor).code
    }
}

fn advance(world: u64) {
    let mut work = DisunityAdvance::default();
    unsafe { assert_eq!(disunity_world_advance(world, 1, 10, &mut work).code, 0) };
    while work.kind == 1 {
        let resumed =
            unsafe { disunity_world_resume(world, work.ticket, 0, std::ptr::null(), 0, &mut work) };
        assert_eq!(resumed.code, 0);
    }
}

type Read = unsafe extern "C" fn(u64, u32, *mut u8, u32, *mut u32) -> DisunityResult;

fn read_with(world: u64, read: Read) -> String {
    let mut buffer = [0u8; 256];
    let mut written = 0;
    let code = unsafe {
        read(
            world,
            0,
            buffer.as_mut_ptr(),
            length_of(&buffer),
            &mut written,
        )
    }
    .code;
    assert_eq!(code, 0);
    String::from_utf8(buffer[..written as usize].to_vec()).expect("text is UTF-8")
}

fn length_of(buffer: &[u8]) -> u32 {
    u32::try_from(buffer.len()).expect("test buffer fits u32")
}

/// The dynamic phase's (committed text, preedit).
fn read(world: u64) -> (String, String) {
    (
        read_with(world, disunity_input_text_read),
        read_with(world, disunity_input_preedit_read),
    )
}

fn destroy(world: u64) {
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn committed_text_reaches_the_frame_that_receives_it_and_no_later_one() {
    let world = focused_world();
    assert_eq!(push(world, 10, ENABLED, ""), 0);
    assert_eq!(push(world, 20, COMMIT, "Rö"), 0);
    assert_eq!(push(world, 30, COMMIT, "ma 2"), 0);
    advance(world);
    assert_eq!(
        read(world).0,
        "Röma 2",
        "commits in one frame are read in order, joined"
    );
    advance(world);
    assert_eq!(read(world).0, "", "a frame without commits reads no text");
    destroy(world);
}

#[test]
fn a_preedit_is_read_until_a_commit_or_cancel_in_the_same_frame_replaces_it() {
    let world = focused_world();
    assert_eq!(preedit(world, 10, "ローマ", Some([0, 9])), 0);
    advance(world);
    assert_eq!(read(world), (String::new(), "ローマ".to_owned()));
    assert_eq!(preedit(world, 110, "ロ", None), 0);
    assert_eq!(push(world, 120, COMMIT, "ローマ"), 0);
    advance(world);
    assert_eq!(
        read(world),
        ("ローマ".to_owned(), String::new()),
        "a commit ends the preedit"
    );
    assert_eq!(preedit(world, 220, "x", None), 0);
    assert_eq!(push(world, 230, CANCEL, ""), 0);
    advance(world);
    assert_eq!(read(world).1, "", "cancel clears the preedit");
    destroy(world);
}

#[test]
fn text_without_window_focus_is_dropped() {
    let world = focused_world();
    assert_eq!(
        disunity_input_push(world, 5, 1000, 2, 0, 0.0).code,
        0,
        "the window loses focus"
    );
    assert_eq!(push(world, 10, COMMIT, "lost"), 0);
    advance(world);
    assert_eq!(read(world).0, "");
    destroy(world);
}

#[test]
fn malformed_text_is_refused_without_queuing_anything() {
    let world = focused_world();
    let invalid_utf8 = [0xffu8, 0xfe];
    let refused =
        unsafe { disunity_input_text_push(world, 10, 1000, COMMIT, invalid_utf8.as_ptr(), 2) }.code;
    assert_ne!(refused, 0, "invalid UTF-8");
    let null_text =
        unsafe { disunity_input_text_push(world, 10, 1000, COMMIT, std::ptr::null(), 3) }.code;
    assert_ne!(null_text, 0, "null text with a length");
    assert_ne!(push(world, 10, 9, "a"), 0, "unknown kind");
    assert_ne!(
        push(world, 10, CANCEL, "a"),
        0,
        "text on a kind that carries none"
    );
    assert_ne!(
        preedit(world, 10, "ö", Some([0, 1])),
        0,
        "cursor inside a character"
    );
    assert_ne!(
        push(world, 10, COMMIT, &"a".repeat(65537)),
        0,
        "commit over 64 KiB"
    );
    advance(world);
    assert_eq!(read(world), (String::new(), String::new()));
    destroy(world);
}

#[test]
fn a_short_buffer_reports_the_needed_length_and_writes_nothing() {
    let world = focused_world();
    assert_eq!(push(world, 10, COMMIT, "abcdef"), 0);
    advance(world);
    let mut small = [b'#'; 3];
    let mut written = 0;
    let code =
        unsafe { disunity_input_text_read(world, 0, small.as_mut_ptr(), 3, &mut written) }.code;
    assert_eq!(
        code,
        result_code::BUDGET,
        "a short buffer is a budget result the caller can retry"
    );
    assert_eq!(written, 6, "the needed length is reported");
    assert_eq!(small, [b'#'; 3], "nothing is written");
    let probe =
        unsafe { disunity_input_text_read(world, 0, std::ptr::null_mut(), 0, &mut written) }.code;
    assert_eq!(
        (probe, written),
        (result_code::BUDGET, 6),
        "a capacity probe reports the length"
    );
    destroy(world);
}
