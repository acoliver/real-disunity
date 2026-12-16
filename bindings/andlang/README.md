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

## Session contract

Call `desktop.run(title, context, draw)` once from the main thread. It returns
zero on success, or prints a diagnostic and returns one. The application keeps
its context alive and exclusively available to the synchronous callback until
`run` returns. Do not unwind, reenter `run`, or submit commands on other threads.

`draw` is `extern "C" fn(*mut u8, i32, i32, i32) -> i32`. Arguments are the
opaque context, 60 Hz steps due (0–5), held key mask and new presses. Consume
edges only on the first step. Submit a full frame even on zero steps; the first
call defines the scene and can register sound clips. Return nonzero to exit.
Text, PCM and geometry are copied; the SDK retains no application slices.

- `camera(eye_y, eye_z, target_z, vertical_fov_degrees)` looks along X=0.
  Right-handed coordinates, Z up, distances in millimetres.
- `shape(kind, [x,y,z], [width,depth,height], rgb, finish)` submits a box,
  sphere, cylinder or bevel box (0–3). Finishes 0–4 are matte, polished,
  metal, marble and emissive. Colors are sRGB `0xRRGGBB`. Keep the same
  count, order, geometry and material in each frame. Only position can vary.
- `label(text,x,y,height,rgb,align)` uses uppercase 5×7 glyphs; alignment
  is left/center/right (0–2). `rect(x,y,width,height,rgb)` draws a solid
  rectangle. Coordinates use a centered 1280×720 logical canvas, Y down.
- `pcm(id,samples)` registers signed 16-bit mono 24 kHz PCM. IDs are stable;
  load once, up to 64 clips and 4 million samples per clip, subject to the
  engine decoded-memory limit. `play(id,percent)` plays once at 0–100 percent;
  `stop()` stops all voices. Desktop playback is optional if no device opens.

## Replay

Run normally for desktop or use `--capture out.png --ticks 180 --script keys.txt
--wav out.wav`. `--size 1280x720` controls either viewport. `--ticks` alone
bounds desktop play. Use `--` before application-specific arguments.
A capture with no ticks draws the initial scene; `--wav` requires 1–36000 ticks.
Captures render the final scene and mix 400 mono samples per tick through the
engine's CPU mixer, without opening a physical output. Output files are replaced.

Scripts use `start_tick duration_ticks key`, zero-based, with blank lines and
`#` comments. Overlapping holds combine; only a rising edge counts as a press.
Key names in bit order from bit 0: `up down left right enter escape space w s p q m r tab f1`.
