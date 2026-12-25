//! Committed window text and IME preedit in the world's ordered input queue, read back per callback phase.
use crate::{DisunityResult, abi::result_code, callbacks::mutate};
use worldrunner_world_simulation::{InputAction, InputEvent, InputPhase, TextInput, TimeSpan};

/// Queues one text observation without a cursor. Kinds: 0 enabled, 1 preedit, 2 commit, 3 cancel, 4 disabled.
/// Text is UTF-8 and only a preedit or a commit carries it. The world checks the text's size and drops text while
/// the window is unfocused.
/// # Safety
/// `text` is readable for `length` bytes when `length` is not zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_text_push(
    world: u64,
    num: u64,
    den: u64,
    kind: u32,
    text: *const u8,
    length: u32,
) -> DisunityResult {
    // SAFETY: `bytes` checks null against `length` before creating the borrowed slice.
    let Some(bytes) = (unsafe { bytes(text, length) }) else {
        return DisunityResult::invalid_argument();
    };
    let Some(input) = text_input(kind, bytes) else {
        return DisunityResult::invalid_argument();
    };
    push(world, num, den, input)
}

/// Queues an IME preedit with its cursor, a start and end UTF-8 byte offset the world checks fall on character
/// boundaries. A null cursor queues the preedit without one.
/// # Safety
/// `text` is readable for `length` bytes when `length` is not zero; `cursor` is null or readable for two u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_preedit_push(
    world: u64,
    num: u64,
    den: u64,
    text: *const u8,
    length: u32,
    cursor: *const u32,
) -> DisunityResult {
    // SAFETY: `bytes` checks null against `length` before creating the borrowed slice.
    let Some(text) = (unsafe { bytes(text, length) }).and_then(|b| std::str::from_utf8(b).ok())
    else {
        return DisunityResult::invalid_argument();
    };
    let cursor =
        // SAFETY: the true branch has two readable `u32` values at `cursor` under the ABI contract.
        (!cursor.is_null()).then(|| unsafe { (*cursor as usize, *cursor.add(1) as usize) });
    push(
        world,
        num,
        den,
        TextInput::Preedit {
            text: text.to_owned(),
            cursor,
        },
    )
}

/// Borrows text bytes when the supplied length is nonzero.
/// # Safety
/// `text` is readable for `length` bytes when `length` is nonzero.
unsafe fn bytes<'a>(text: *const u8, length: u32) -> Option<&'a [u8]> {
    match (text.is_null(), length) {
        (_, 0) => Some(&[]),
        (true, _) => None,
        // SAFETY: `text` is non-null and readable for `length`, as checked by `bytes` callers.
        (false, _) => Some(unsafe { std::slice::from_raw_parts(text, length as usize) }),
    }
}

fn text_input(kind: u32, bytes: &[u8]) -> Option<TextInput> {
    let text = std::str::from_utf8(bytes).ok()?;
    match kind {
        0 if text.is_empty() => Some(TextInput::Enabled),
        1 => Some(TextInput::Preedit {
            text: text.to_owned(),
            cursor: None,
        }),
        2 => Some(TextInput::Commit(text.to_owned())),
        3 if text.is_empty() => Some(TextInput::Cancel),
        4 if text.is_empty() => Some(TextInput::Disabled),
        _ => None,
    }
}

fn push(world: u64, num: u64, den: u64, input: TextInput) -> DisunityResult {
    mutate(world, |session| {
        let timestamp = TimeSpan::new(num, den).map_err(crate::errors::AbiError::from)?;
        session
            .native
            .push_input(&[InputEvent {
                timestamp,
                action: InputAction::Text(input),
            }])
            .map_err(crate::errors::AbiError::from)
    })
}

/// Reads the phase's committed text: every commit of the frame, joined in order. No partial copies: a capacity
/// probe returns BUDGET and the required byte count.
/// # Safety
/// `output` is writable for `capacity` bytes and `written` for one u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_text_read(
    world: u64,
    phase: u32,
    output: *mut u8,
    capacity: u32,
    written: *mut u32,
) -> DisunityResult {
    // SAFETY: the public read entry points pass caller-provided outputs under their documented contract.
    unsafe {
        read(
            world,
            phase,
            Output {
                output,
                capacity,
                written,
            },
            |events| frame_text(events).0,
        )
    }
}

/// Reads the phase's preedit: the last preedit of the frame not followed by a commit, cancel or disable. Copies
/// like [`disunity_input_text_read`].
/// # Safety
/// `output` is writable for `capacity` bytes and `written` for one u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_preedit_read(
    world: u64,
    phase: u32,
    output: *mut u8,
    capacity: u32,
    written: *mut u32,
) -> DisunityResult {
    // SAFETY: the public read entry points pass caller-provided outputs under their documented contract.
    unsafe {
        read(
            world,
            phase,
            Output {
                output,
                capacity,
                written,
            },
            |events| frame_text(events).1.to_owned(),
        )
    }
}

struct Output {
    output: *mut u8,
    capacity: u32,
    written: *mut u32,
}

/// Reads one input phase into the supplied output buffers.
/// # Safety
/// `out.output` is writable for `out.capacity` bytes and `out.written` is writable for one value.
unsafe fn read(
    world: u64,
    phase: u32,
    out: Output,
    project: impl Fn(&[TextInput]) -> String,
) -> DisunityResult {
    if phase > 1 || out.written.is_null() || (out.output.is_null() && out.capacity != 0) {
        return DisunityResult::invalid_argument();
    }
    let mut fits = true;
    let result = mutate(world, |session| {
        let phase = if phase == 1 {
            InputPhase::Fixed
        } else {
            InputPhase::Dynamic
        };
        let text = project(&session.native.input(phase).text);
        let length = u32::try_from(text.len()).map_err(|_| "text length exceeds u32")?;
        // SAFETY: `written` is non-null and writable for one value, as checked above.
        unsafe { *out.written = length };
        fits = length <= out.capacity;
        if fits && length != 0 {
            // SAFETY: `output` is non-null and writable for `text.len()` bytes because `fits` and nonzero length were checked.
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out.output, text.len()) };
        }
        Ok(())
    });
    if result.code == 0 && !fits {
        return DisunityResult {
            code: result_code::BUDGET,
            detail: 0,
        };
    }
    result
}

fn frame_text(events: &[TextInput]) -> (String, &str) {
    let mut commit = String::new();
    let mut preedit = "";
    for event in events {
        match event {
            TextInput::Commit(text) => {
                commit.push_str(text);
                preedit = "";
            }
            TextInput::Preedit { text, .. } => preedit = text,
            TextInput::Cancel | TextInput::Disabled => preedit = "",
            TextInput::Enabled => {}
        }
    }
    (commit, preedit)
}
