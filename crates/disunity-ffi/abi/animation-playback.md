# Animation playback

Managed animation commands reach the world through twelve exports. A clip is
registered with `disunity_animation_clip_register` from its name, length, frame
rate and wrap mode and its transform curves: each curve names a path below the
animator's object, a target kind (translation, rotation or scale) and its
component curves, each a channel index with keyed values, slopes and weights.
The registration also takes `unsupported_count` `DisunityUnsupportedCurve`
records, each a null-terminated UTF-8 description of a curve the clip holds that
the world cannot play, naming its path, component type and property. The world
lists each description as an evaluation diagnostic for the clip.
A controller is registered with `disunity_animation_controller_register` from
its name, its states (short and full-path name hashes, the registered clip
handle or 0 for none, and a speed) and its default state index. Clip and
controller handles are one greater than the world's dense ids. The first
handle is 1. Zero means no clip or controller. A handle belongs to the world
that registered it and expires when that world is unloaded.

Registration copies its inputs. Keep the null-terminated UTF-8 names and
paths, unsupported descriptions, state records, transform curves, component
arrays and key arrays valid at stable addresses until the registration call
returns. The world keeps no pointers into those buffers. A rejected registration
leaves the output handle unchanged.

An animator's controller is set with `disunity_animator_controller_write` (0
clears it). `disunity_animator_play` enters a state by short or full-path hash
at a normalized time; `disunity_animator_play_fixed` enters the same state at
a time in seconds; `disunity_animator_has_state` writes 1 when the
animator's controller has a state with the given short or full-path hash and
0 otherwise, including when it plays no controller. `disunity_animator_speed_write`
and `disunity_animator_speed_read` set and read the animator's speed;
`disunity_animator_pause` and `disunity_animator_resume` hold and resume it.
`disunity_animator_state_read` returns the current state, or `present` 0 when
the animator plays no controller, and `disunity_animator_diagnostics_count`
returns how many diagnostics the last evaluation recorded.

A clip may have no transform curves. Each supplied transform curve needs at
least one component, with a unique index per component: 0 through 2 for
translation and scale or 0 through 3 for rotation. Missing components keep
their current values before rotation normalization. The ABI checks the record
shapes and indices. The world rejects invalid handles, unknown state hashes,
non-finite times and speeds, and invalid curves.
