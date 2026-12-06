# Offscreen camera setup destination

`disunity_offscreen_setup_camera` records the camera's matrices and destination.
`bind_targets` is 1 for context setup, which also installs the camera's attachments, and 0 for command-buffer setup, which preserves them.
The optional `buffers` array holds the color count (one to eight), depth ID (zero for none), and color IDs in output order.
A null pointer represents no explicit camera buffers.

Graphics snapshot `WORK` version 3 adds a boolean after the buffers of `SetupCamera` (opcode 11).
The boolean records whether setup binds attachments; all other opcodes and sections keep their layout.
