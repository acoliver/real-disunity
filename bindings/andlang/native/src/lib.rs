//! Andlang ABI for worldrunner’s public desktop application interface.
use std::cell::RefCell;
use worldrunner::scene::viewer::desktop::{
    self, Application, Camera, Frame, Kind, Material, Object, PointLight, Primitive, Quad, Sounds,
    Texture,
};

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
impl Application for Client {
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
pub unsafe extern "C" fn rd_run(
    title: *const u8,
    len: usize,
    context: *mut u8,
    draw: Draw,
    cli: i32,
) -> i32 {
    // SAFETY: title is a live borrowed UTF-8 view from Andlang.
    let result = unsafe { copy_text(title, len) }.and_then(|name| {
        let options = if cli != 0 {
            desktop::parse(std::env::args_os().skip(1))?
        } else {
            desktop::Options::default()
        };
        desktop::run(&mut Client { context, draw }, &name, options)
    });
    match result {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("desktop: {reason}");
            1
        }
    }
}

/// # Safety
/// `name` must point to `len` readable UTF-8 bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rd_key(name: *const u8, len: usize, mask: i32) {
    record(|c| {
        // SAFETY: caller lends the string until return.
        c.frame
            .setup
            .keys
            .insert(unsafe { copy_text(name, len) }?, mask);
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn rd_canvas(w: i32, h: i32) {
    record(|c| {
        c.frame.setup.canvas = [w, h];
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn rd_camera(x: i32, y: i32, z: i32, tx: i32, ty: i32, tz: i32, fov: i32) {
    record(|c| {
        c.frame.camera = Camera {
            eye: [x, y, z],
            target: [tx, ty, tz],
            fov,
        };
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn rd_primitive(id: usize, kind: i32, w: i32, d: i32, h: i32) {
    record(|c| {
        let meshes = &mut c.frame.setup.meshes;
        if id != meshes.len() {
            return Err("mesh IDs must be consecutive from zero".into());
        }
        let kind = match kind {
            0 => Kind::Box,
            1 => Kind::Sphere,
            2 => Kind::Cylinder,
            3 => Kind::BevelBox,
            _ => return Err("invalid primitive kind".into()),
        };
        meshes.push(Primitive {
            kind,
            size: [w, d, h],
        });
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn rd_material(id: usize, rgb: u32, roughness: u32, metalness: u32, emission: u32) {
    record(|c| {
        let materials = &mut c.frame.setup.materials;
        if id != materials.len() {
            return Err("material IDs must be consecutive from zero".into());
        }
        materials.push(Material {
            rgb,
            roughness,
            metalness,
            emission,
            albedo: None,
            surface: None,
        });
        Ok(())
    });
}

/// # Safety
/// `bytes` must lend `len` readable bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rd_texture(
    id: usize,
    surface: i32,
    w: u32,
    h: u32,
    bytes: *const u8,
    len: usize,
) {
    record(|c| {
        let material = c
            .frame
            .setup
            .materials
            .get_mut(id)
            .ok_or("unknown material")?;
        if bytes.is_null()
            || len == 0
            || len > isize::MAX as usize
            || w.checked_mul(h)
                .and_then(|n| n.checked_mul(4))
                .map(|n| n as usize)
                != Some(len)
        {
            return Err("expected width × height RGBA8 bytes".into());
        }
        let slot = if surface == 0 {
            &mut material.albedo
        } else {
            &mut material.surface
        };
        // SAFETY: input is borrowed from Andlang until this function returns.
        *slot = Some(Texture {
            size: [w, h],
            bytes: unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec(),
        });
        Ok(())
    });
}

#[repr(C)]
pub struct Light {
    x: i32,
    y: i32,
    z: i32,
    r: u32,
    g: u32,
    b: u32,
    intensity: u32,
    range: u32,
    specular: u32,
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_light(p: Light) {
    record(|c| {
        c.frame.setup.lights.push(PointLight {
            pos: [p.x, p.y, p.z],
            tint: [p.r, p.g, p.b],
            intensity: p.intensity,
            range: p.range,
            specular: p.specular,
        });
        Ok(())
    });
}

#[repr(C)]
pub struct Sky {
    zenith: u32,
    horizon: u32,
    x: i32,
    y: i32,
    z: i32,
    irradiance: u32,
    sky: u32,
    ground: u32,
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_environment(p: Sky) {
    record(|c| {
        let env = &mut c.frame.setup.environment;
        env.zenith = p.zenith;
        env.horizon = p.horizon;
        env.sun = [p.x, p.y, p.z];
        env.irradiance = p.irradiance;
        env.sky = p.sky;
        env.ground = p.ground;
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_shadows(extent: u32, occlusion: u32, radius: u32) {
    record(|c| {
        let env = &mut c.frame.setup.environment;
        env.shadow_extent = extent;
        env.occlusion = occlusion;
        env.radius = radius;
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_object(mesh: u32, material: u32, x: i32, y: i32, z: i32) {
    record(|c| {
        c.frame.objects.push(Object {
            mesh,
            material,
            pos: [x, y, z],
        });
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn rd_quad(x: f32, y: f32, w: f32, h: f32, rgb: u32) {
    record(|c| {
        c.frame.ui.push(Quad {
            rect: [x, y, w, h],
            rgb,
        });
        Ok(())
    });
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
        let bytes = desktop::wav(unsafe { std::slice::from_raw_parts(samples, len) });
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
