# Revisioned graphics snapshots

`disunity_graphics_snapshot` takes the host's last applied take serial after the world handle.
Serial `0` requests the packed `DGSN` frame and is used by the managed reader and synchronous GPU flushes.
Other serials request the revisioned `DGSD` frame, with one `Full` or `Same` entry for each section.
The base serial is the last delivered take when it matches the request; otherwise the base is zero and every section is full.
A size query freezes the take until a successful copy or the next world advance.
Only a successful copy publishes a delta base.

Serial `u64::MAX` requests a complete `DGSD` frame.
Use it to start a stream or to recover from a rejected frame.
When the last delivery is still frozen, the library re-encodes that take at the same serial, without draining new work.
A world advance releases the frozen delivery; an uncollected size query invalidates the delta base.
