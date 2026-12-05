# Graphics snapshot sections

The `disunity_graphics_snapshot` size and copy calls transfer one `DGSN` frame from world-simulation to the host.
This document describes the frame the Rust host and managed test readers consume.

## Frame and payloads

All integers are little-endian and headers have no padding.
A frame starts with `DGSN`, a `u32` framing version (31), and a `u32` body byte length.
The body holds consecutive sections, each with a four-byte tag, a `u16` version, a `u32` payload byte length, and the payload.
The writer emits sections in ascending tag order; readers accept sections in any order.
Tags occur at most once per frame.
Unknown tags are skipped by length unless a consumed section requires or references them.

| Section | Version | Payload |
| --- | --- | --- |
| `WORK` | 2 | Counted records in call order. Ordinary opcodes remain inline. Opcode 255 gives a provider tag and `u32` row. Opcode 24 is unassigned. |
| `BATC` | 1 | Counted batch-draw bodies: mesh, material, submesh, pass, buffer and window, metadata, visible indices and pass tags. |
| `BFLG`, `BLYR`, `BLST`, `BSPL` | 1 | Dense `BATC` columns: flags (`u32`), layer (`u32`), renderer list (`u64`), split visibility mask (`u32`). |
| `LIST` | 1 | Counted renderer-list create and draw records, including their opcodes. |
| `REND` | 1 | Counted renderer views: transform, geometry tag, layers, shadow mode, materials, queue, sorting and property blocks. |
| `MESH`, `GMSH` | 1 | Counted geometry providers ordered by renderer index. Each row starts with its `u32` renderer index. |
| `CNVS` | 1 | `u32` count of unsupported canvas clips, including for snapshots with no canvas leaves. |
| `SETS` | 1 | Renderer-index sets, work-ordinal to set-index map, and omitted skinned renderer count. |
| `SHDR`, `MATL` | 1 | Shader and material tables. |
| `RTEX` | 1 | Render-texture table, including explicit depth/stencil formats. |
| `GLOB`, `ENVR` | 1 | Optional initial global replay state, and scene environment. |
| `CAMR`, `LGHT` | 1 | Camera views and lights. |
| `CSHD`, `CBUF` | 1 | Compute shaders and buffers. |
| `DEPS` | 1 | `u32` count followed by pairs of owner and required tags. |

`MESH` stores the asset ID; mesh channels have their own ABI.
`GMSH` stores a colour byte (`1` for canvas gamma, `2` for linear), component handle, sort origin, tint and indexed geometry with normals.
Canvas and sprite views share the same geometry layout and differ in how the consumer treats RGB.
Each `BATC` and `LIST` row is referenced once, in increasing order within its own table, so the reader can stream those rows while replaying `WORK`.
Global writes stay at their original work ordinals.

Core sections are required even when empty.
A reader only follows dependencies of sections it consumes and must understand each required tag at its declared version.
A reader rejects duplicate tags, truncated or overlong lengths, trailing bytes inside decoded sections, mismatched column counts, and out-of-range references.
The standalone headerless work helpers have their own encoding contract.

## Adding fields and sections

Add a dense column for an additive per-row field.
Give the column a fresh tag and a section version starting at 1 in its own file in `crates/world-simulation/src/graphics/snapshot_wire/sections/`.
Write a `u32` count followed by values in the base table's row order, and require the count to match the base table.
Encode an optional value with one option byte per row.
Register the descriptor on one line in the sorted registry.
Declare required columns through the owner's dependency mechanism so an older reader cannot consume the owner without understanding the new field.
Leave optional columns out of `DEPS` when skipping them preserves the meaning of the base table.
Update readers that use the column; readers of unrelated sections need no changes.

An incompatible payload change bumps that tag's version alone.
Adding a section or column leaves the framing version unchanged.
Two sections can still conflict if their registry lines are inserted at the same place, and two changes to a single payload or domain type can still conflict.

Match sectioned snapshot writers and readers even when their C ABI hashes agree.
The framing check rejects positional snapshots, including version 30.
Camera-canvas placement, including the canvas layer, is carried by `DisunityUiDraw` in the UI presentation ABI, outside `DGSN`.
Changes to C record layouts or exports still require bindings regeneration and peer rebuilds.
