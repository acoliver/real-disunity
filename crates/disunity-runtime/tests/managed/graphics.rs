//! In-process assertions over the same store the managed imports write to.
use netcorehost::hostfxr::Hostfxr;
use netcorehost::pdcstring::PdCString;
use std::{
    ffi::{CString, OsStr, c_char, c_void},
    panic::catch_unwind,
    path::Path,
    sync::OnceLock,
};

// CoreCLR keeps the hosting library mapped for the life of the process.
static HOSTFXR: OnceLock<Hostfxr> = OnceLock::new();
use worldrunner_disunity_ffi::{graphics_snapshot::take_graphics_snapshot, pinned_export_count};

#[path = "graphics_properties.rs"]
mod properties;
#[path = "graphics_work.rs"]
mod work;

#[repr(C)]
struct View<T> {
    ptr: *const T,
    len: usize,
}
impl<T> From<&[T]> for View<T> {
    fn from(value: &[T]) -> Self {
        Self {
            ptr: value.as_ptr(),
            len: value.len(),
        }
    }
}
fn text(value: &str) -> View<u8> {
    value.as_bytes().into()
}

type Receive = extern "C" fn(isize, u32, *const c_void) -> i32;
type Take = extern "C" fn(u64, u32, isize, Receive) -> i32;
type Outcome = Result<(), String>;
struct Sink {
    context: isize,
    receive: Receive,
}
impl Sink {
    fn emit<T>(&self, kind: u32, row: &T) -> Outcome {
        match (self.receive)(self.context, kind, std::ptr::from_ref(row).cast()) {
            0 => Ok(()),
            _ => Err(format!("managed assertion receiver refused row {kind}")),
        }
    }
}

#[repr(C)]
struct MaterialBinding {
    material: u64,
    buffer: u64,
    name: View<u8>,
}
#[repr(C)]
struct Buffer {
    id: u64,
    contents: View<u8>,
}

extern "C" fn take(world: u64, sections: u32, context: isize, receive: Receive) -> i32 {
    let run = || -> Outcome {
        let frame = take_graphics_snapshot(world).map_err(|error| error.to_string())?;
        let sink = Sink { context, receive };
        if sections & 1 != 0 {
            for (index, command) in frame.work.iter().enumerate() {
                let layers = frame.record_renderers(index).map(|set| {
                    set.iter()
                        .map(|&index| frame.renderers[index as usize].layer)
                        .collect::<Vec<_>>()
                });
                work::emit(&sink, command, layers.as_deref())?;
            }
        }
        if sections & 2 != 0 {
            let global = (*frame.global)
                .as_ref()
                .ok_or("missing replay start state")?;
            properties::arrays(&sink, &global.properties, 100)?;
        }
        if sections & 4 != 0 {
            for (id, material) in frame.materials.iter() {
                sink.emit(101, &id.to_bits())?;
                for (name, buffer) in &material.buffers {
                    sink.emit(
                        102,
                        &MaterialBinding {
                            material: id.to_bits(),
                            buffer: buffer.to_bits(),
                            name: text(name),
                        },
                    )?;
                }
            }
            for (id, buffer) in frame.compute_buffers.iter() {
                sink.emit(
                    103,
                    &Buffer {
                        id: id.to_bits(),
                        contents: buffer.contents.as_slice().into(),
                    },
                )?;
            }
        }
        Ok(())
    };
    match catch_unwind(run) {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => {
            eprintln!("typed test take failed: {error}");
            1
        }
        Err(_) => 2,
    }
}

pub(super) fn run(directory: &Path, artifacts: &Path, selector: Option<&str>) {
    std::hint::black_box(pinned_export_count());
    let name = |value: &str| PdCString::from_os_str(OsStr::new(value)).unwrap();
    let path = |file: &str| PdCString::from_os_str(directory.join(file).as_os_str()).unwrap();
    let hostfxr = HOSTFXR.get_or_init(|| super::hostfxr_path::load_hostfxr().unwrap());
    let config = hostfxr
        .initialize_for_runtime_config(path("Disunity.Tests.runtimeconfig.json"))
        .unwrap();
    let loader = config
        .get_delegate_loader_for_assembly(path("Disunity.Tests.dll"))
        .unwrap();
    let run = *loader.get_function_with_unmanaged_callers_only::<unsafe extern "system" fn(Take, *const c_char, *const c_char) -> i32>(
        &name("GraphicsTestHost, Disunity.Tests"), &name("Run"),
    ).unwrap();
    let selector = selector.map(|value| CString::new(value).unwrap());
    let artifacts = CString::new(artifacts.to_str().unwrap()).unwrap();
    // SAFETY: the managed entry point borrows the selector and retains the callback only during Run.
    assert_eq!(
        unsafe {
            run(
                take,
                selector.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                artifacts.as_ptr(),
            )
        },
        0
    );
}
