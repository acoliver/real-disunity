# In-process graphics extraction

`disunity_graphics_snapshot` is removed from the C ABI, along with packed and revisioned
byte delivery, size queries and serials. Those protocols are described in the historical
[sectioned snapshot](graphics-snapshot-sections.md) and [delta delivery](graphics-snapshot-delta.md)
entries.

The linked Rust host takes a `GraphicsSnapshot` through
`worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot`. The take validates renderer
and record sets, drains pending work once, and includes resources named by the latest UI
presentation. The synchronous `disunity_gpu_flush` call still invokes the registered host callback
with the store lock released. The Rust callback takes the same typed snapshot and writes results
back through the existing compute buffer ABI.
