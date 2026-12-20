# Animation playback

Managed animation commands reach the world through ten exports. A clip is
registered with `disunity_animation_clip_register` from its name, length, frame
rate and wrap mode and its transform curves: each curve names a path below the
animator's object, a target kind (translation, rotation or scale) and its
component curves, each a channel index with keyed values, slopes and weights.
A controller is registered with `disunity_animation_controller_register` from
its name, its states (short and full-path name hashes, the registered clip
handle or 0 for none, and a speed) and its default state index. Clip and
controller handles are the world's dense ids, so a handle names one asset in
one world.

An animator's controller is set with `disunity_animator_controller_write` (0
clears it). `disunity_animator_play` enters a state by short or full-path hash
at a normalized time; `disunity_animator_speed_write` and
`disunity_animator_speed_read` set and read the animator's speed;
`disunity_animator_pause` and `disunity_animator_resume` hold and resume it.
`disunity_animator_state_read` returns the current state, or `present` 0 when
the animator plays no controller, and `disunity_animator_diagnostics_count`
returns how many diagnostics the last evaluation recorded. All validation
stays in the world: invalid handles, unknown state hashes, non-finite times
and speeds, and curves the world rejects return the world's error.
