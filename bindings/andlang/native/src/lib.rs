//! Desktop scene and application callback boundary for Andlang.
mod audio;
mod host;
mod scene;
mod ui;

#[derive(Clone, Default, PartialEq)]
struct Frame {
    objects: Vec<Shape>,
    ui: Vec<Widget>,
    camera: [i32; 4],
}
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    kind: i32,
    pos: [i32; 3],
    size: [i32; 3],
    rgb: u32,
    finish: i32,
}
#[derive(Clone, PartialEq)]
struct Widget {
    text: String,
    x: i32,
    y: i32,
    scale: i32,
    rgb: u32,
    align: i32,
}
#[derive(Default)]
struct Sounds {
    clips: Vec<(i32, Vec<u8>)>,
    plays: Vec<(i32, i32)>,
    stop: bool,
}
use std::cell::RefCell;

// No Rust references survive the call into application code. Commands are copied
// into a buffer on the viewer thread, not queued across threads or sessions.
#[derive(Default)]
struct Commands {
    frame: Frame,
    sounds: Sounds,
    error: Option<String>,
}
thread_local! { static CURRENT: RefCell<Option<Commands>> = const { RefCell::new(None) }; }

fn record(f: impl FnOnce(&mut Commands) -> Result<(), String>) {
    CURRENT.with_borrow_mut(|slot| {
        if let Some(commands) = slot
            && commands.error.is_none()
        {
            commands.error = f(commands).err();
        }
    });
}

type Draw = extern "C" fn(*mut u8, i32, i32, i32) -> i32;
struct Client {
    context: *mut u8,
    draw: Draw,
}
impl Client {
    fn frame(
        &mut self,
        steps: i32,
        held: i32,
        pressed: i32,
    ) -> Result<(Frame, Sounds, bool), String> {
        if CURRENT.with_borrow(Option::is_some) {
            return Err("nested desktop session".into());
        }
        CURRENT.set(Some(Commands::default()));
        let result = (self.draw)(self.context, steps, held, pressed);
        let Commands {
            frame,
            sounds,
            error,
        } = CURRENT.take().ok_or("missing command frame")?;
        if let Some(reason) = error {
            return Err(reason);
        }
        Ok((frame, sounds, result != 0))
    }
}

/// # Safety
/// `ptr` must describe `len` readable elements for the duration of this call.
unsafe fn copy_text(ptr: *const u8, len: usize) -> Result<String, String> {
    if len == 0 || len > 1024 || ptr.is_null() {
        return Err("expected 1..1024 UTF-8 bytes".into());
    }
    // SAFETY: the caller lends a nonempty slice; no pointer is retained.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|e| e.to_string())
}

/// # Safety
/// Caller owns the title bytes and context for the entire synchronous session.
/// The callback runs on the calling thread and must not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rd_run(title: *const u8, len: usize, context: *mut u8, draw: Draw) -> i32 {
    // SAFETY: title is a live borrowed UTF-8 view from Andlang.
    let result = unsafe { copy_text(title, len) }
        .and_then(|name| host::run(Client { context, draw }, &name));
    match result {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("desktop: {reason}");
            1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rd_camera(y: i32, z: i32, target: i32, fov: i32) {
    record(|c| {
        c.frame.camera = [y, z, target, fov];
        Ok(())
    });
}
#[repr(C)]
pub struct Primitive {
    kind: i32,
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    d: i32,
    h: i32,
    rgb: u32,
    finish: i32,
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_shape(p: Primitive) {
    record(|c| {
        if c.frame.objects.len() >= 4096 {
            return Err("object limit exceeded".into());
        }
        c.frame.objects.push(Shape {
            kind: p.kind,
            pos: [p.x, p.y, p.z],
            size: [p.w, p.d, p.h],
            rgb: p.rgb,
            finish: p.finish,
        });
        Ok(())
    });
}
/// # Safety
/// The UTF-8 slice must be readable until this call returns; zero length denotes a rectangle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rd_widget(
    text: *const u8,
    len: usize,
    x: i32,
    y: i32,
    scale: i32,
    rgb: u32,
    align: i32,
) {
    record(|c| {
        if c.frame.ui.len() >= 1024 {
            return Err("widget limit exceeded".into());
        }
        // SAFETY: text is borrowed for this call only.
        let text = if len == 0 {
            String::new()
        } else {
            unsafe { copy_text(text, len) }?
        };
        c.frame.ui.push(Widget {
            text,
            x,
            y,
            scale,
            rgb,
            align,
        });
        Ok(())
    });
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let size = u32::try_from(samples.len() * 2).expect("bounded input");
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend(b"RIFF");
    bytes.extend((size + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(24000u32.to_le_bytes());
    bytes.extend(48000u32.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
    }
    bytes
}
/// # Safety
/// `samples` points to `len` initialized, aligned mono samples valid until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rd_pcm(id: i32, samples: *const i16, len: usize) {
    record(|c| {
        if samples.is_null() || len == 0 || len > 4_000_000 || c.sounds.clips.len() >= 64 {
            return Err("invalid PCM clip".into());
        }
        // SAFETY: Andlang lends the slice for the duration of the call.
        let bytes = wav(unsafe { std::slice::from_raw_parts(samples, len) });
        c.sounds.clips.push((id, bytes));
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_play(id: i32, gain: i32) {
    record(|c| {
        c.sounds.plays.push((id, gain));
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_stop() {
    record(|c| {
        c.sounds.plays.clear();
        c.sounds.stop = true;
        Ok(())
    });
}
