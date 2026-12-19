# Andlang desktop binding (experimental)

`desktop` connects an Andlang executable to the `worldrunner` retained viewer.
This is a narrow handwritten C ABI, not a general Rust API importer. The standalone
Cargo workspace builds `rd_desktop` as a shared library. It does not require a
managed host. Linux x86-64 is the tested platform. Install Rust, a C toolchain,
ALSA development files, a Vulkan driver and Andlang.

```sh
cd bindings/andlang/native
cargo build --locked --release
cargo test --locked --lib
cargo fmt --check
cargo clippy --locked --no-deps --all-targets -- -D warnings
```

Use the parent Andlang package as a `desktop` path dependency. Add the native
release directory to `LIBRARY_PATH` for the linker and `LD_LIBRARY_PATH` for the
loader on Linux. Keep both halves at the same revision.

## Calling the public desktop API

This binding forwards to [the same API used by Rust applications](../../crates/scene-viewer/README.md#fixed-step-applications).
`desktop.run(title, context, draw, cli)` borrows your context synchronously on
the calling thread. Set `cli` to true to opt into the engine's replay and window
arguments. Do not unwind through the callback, nest sessions or submit commands
from other threads. `run` returns zero on success, one on error.

`draw` is `extern "C" fn(*mut u8, i32, i32, i32) -> i32`. Arguments are context,
step count, held mask and pressed mask. Consume edges on the first step only.
Return nonzero to exit. The SDK copies all borrowed text, texture and PCM data.

- On the first (zero-step) callback register `key(name, mask)` for each key,
  `canvas(width,height)`, `primitive(id,kind,size)` and `material(id,rgb,roughness,
  metalness,emission)`. IDs in each catalog start at zero and increase by one.
  Mesh kinds: `BOX`, `SPHERE`, `CYLINDER`, `BEVEL_BOX`. Optional `texture` attaches
  tightly packed RGBA8 to a registered material: false for sRGB albedo, true for
  linear surface channels. Author illumination with `light`, `environment`, `shadows`.
- Every frame submit `camera(eye,target,fov)`, `object(mesh,material_id,pos)` and
  any `quad(x,y,width,height,rgb)` overlays. Instance counts and references may
  change. Positions and full extents are millimetres; colors are `0xRRGGBB`.
- `pcm(id,samples)` registers signed mono 24 kHz PCM; `play(id,percent)` and
  `stop()` control voices. The engine owns playback and offline mixing.
