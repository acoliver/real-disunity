//! Clips, controllers and the playback of the animators that play them.
//!
//! A clip holds keyed curves for the local translation, rotation and scale of objects named by
//! their path below the animator's object. A controller lists states, each playing one clip at
//! its own speed. Each animator component has its own playback: the controller it plays, its
//! current state and the state time. Animators that share a controller share nothing else.
//!
//! Once a frame, after `Update` and before `LateUpdate`, every enabled animator on an active
//! object advances its state time by the frame's scaled delta times its own speed and the
//! state's speed, samples the state's clip at that time and writes the sampled channels to the
//! local transforms of the objects the curves name. Channels a clip does not animate keep their
//! values. A looping clip wraps its time into its length; another holds its last pose.
//!
//! Each evaluation lists what kept the clip from moving something (see
//! [`AnimationDiagnostic`]), so an inert clip can be told from one that holds a still pose.

mod evaluate;
mod sample;

use std::collections::BTreeMap;

use crate::{ComponentDesc, ComponentError, ComponentHandle, World, WorldError};

/// Which sides of a key use authored Bezier weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightedMode {
    None,
    In,
    Out,
    Both,
}

/// One key of a curve: value, slopes and optional Bezier tangent weights.
/// An infinite slope makes the segment it bounds hold its left key's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub in_weight: f32,
    pub out_weight: f32,
    pub weighted_mode: WeightedMode,
}

/// A keyed curve: cubic Hermite segments between keys in ascending time, holding the first key
/// before it and the last after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub keys: Vec<Key>,
}

/// The transform channel a curve set animates: x, y, z for translation and scale, and x, y, z, w
/// for rotation, whose sampled quaternion is normalized. Missing components retain their current value.
#[derive(Clone, Debug, PartialEq)]
pub enum CurveTarget {
    Translation([Option<Curve>; 3]),
    Rotation([Option<Curve>; 4]),
    Scale([Option<Curve>; 3]),
}

/// The curves of one transform channel of the object at `path` below the animator's object:
/// names joined by `/`, empty for the animator's object itself.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformCurve {
    pub path: String,
    pub target: CurveTarget,
}

/// How a clip maps state time outside its duration to a sampled time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapMode {
    Clamp,
    Loop,
    PingPong,
}

/// A clip of `length` seconds. `unsupported` describes each curve the clip's source holds that
/// the world cannot play; every evaluation of the clip lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationClip {
    pub name: String,
    pub length: f32,
    pub frame_rate: f32,
    pub wrap: WrapMode,
    pub curves: Vec<TransformCurve>,
    pub unsupported: Vec<String>,
}

/// A state of a controller's single layer. A state is played by either of its hashes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerState {
    pub short_name_hash: i32,
    pub full_path_hash: i32,
    /// The clip the state plays; `None` plays nothing and is listed.
    pub clip: Option<AnimationClipId>,
    pub speed: f32,
}

/// A controller with one layer of states, entered at `default_state`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatorController {
    pub name: String,
    pub states: Vec<ControllerState>,
    pub default_state: usize,
}

/// A clip stored in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnimationClipId(u32);

impl AnimationClipId {
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
    pub const fn to_u32(self) -> u32 {
        self.0
    }
}

/// A controller stored in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnimatorControllerId(u32);

impl AnimatorControllerId {
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
    pub const fn to_u32(self) -> u32 {
        self.0
    }
}

/// What kept an animator's last evaluation from moving something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnimationDiagnostic {
    /// A curve of the clip's source the world cannot play, as the clip describes it.
    UnsupportedCurve(String),
    /// No object is at this path below the animator's object, so its curves move nothing.
    UnresolvedPath(String),
    /// The sampled rotation at this path has no direction, so it was not written.
    DegenerateRotation(String),
    /// The current state plays no clip.
    NoClip,
}

/// An animator's current state and where it is in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatorStateInfo {
    pub short_name_hash: i32,
    pub full_path_hash: i32,
    pub clip: Option<AnimationClipId>,
    /// Seconds into the state, counting every loop.
    pub time: f64,
    /// `time` in clip lengths, counting every loop; 0 for a clip of no length.
    pub normalized_time: f64,
    pub length: f32,
    pub looping: bool,
    /// The state's own speed.
    pub speed: f32,
}

/// Where Play enters a state: in clip lengths or in seconds.
#[derive(Clone, Copy)]
enum StateTime {
    Normalized(f32),
    Seconds(f32),
}

/// One animator's playback.
#[derive(Clone, Debug)]
pub(crate) struct Playback {
    controller: Option<AnimatorControllerId>,
    state: usize,
    time: f64,
    speed: f32,
    /// Set when the state or its time was just chosen: the next evaluation samples that time
    /// without advancing it.
    hold: bool,
    paused: bool,
    diagnostics: Vec<AnimationDiagnostic>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            controller: None,
            state: 0,
            time: 0.0,
            speed: 1.0,
            hold: true,
            paused: false,
            diagnostics: Vec::new(),
        }
    }
}

impl Playback {
    fn enter(&mut self, state: usize, time: f64) {
        self.state = state;
        self.time = time;
        self.hold = true;
    }
}

/// The clips and controllers of a world and the playback of its animators.
#[derive(Clone, Default)]
pub(crate) struct Animation {
    clips: Vec<AnimationClip>,
    controllers: Vec<AnimatorController>,
    playback: BTreeMap<ComponentHandle, Playback>,
}

fn invalid(reason: &'static str) -> WorldError {
    WorldError::InvalidComponent(ComponentError::InvalidAnimation(reason))
}

fn validate_curve(curve: &Curve) -> Result<(), WorldError> {
    if curve.keys.is_empty() {
        return Err(invalid("a curve has no keys"));
    }
    let finite = curve.keys.iter().all(|key| {
        key.time.is_finite()
            && key.value.is_finite()
            && !key.in_slope.is_nan()
            && !key.out_slope.is_nan()
            && (0.0..=1.0).contains(&key.in_weight)
            && (0.0..=1.0).contains(&key.out_weight)
    });
    if !finite {
        return Err(invalid(
            "a key's time or value is not finite, or a slope is NaN",
        ));
    }
    if curve
        .keys
        .windows(2)
        .any(|pair| pair[0].time >= pair[1].time)
    {
        return Err(invalid("a curve's key times do not ascend"));
    }
    Ok(())
}

fn validate_clip(clip: &AnimationClip) -> Result<(), WorldError> {
    if !clip.length.is_finite()
        || clip.length < 0.0
        || !clip.frame_rate.is_finite()
        || clip.frame_rate <= 0.0
    {
        return Err(invalid("a clip's duration or frame rate is invalid"));
    }
    for curve in &clip.curves {
        match &curve.target {
            CurveTarget::Translation(curves) | CurveTarget::Scale(curves) => {
                curves.iter().flatten().try_for_each(validate_curve)?;
            }
            CurveTarget::Rotation(curves) => {
                curves.iter().flatten().try_for_each(validate_curve)?;
            }
        }
    }
    if clip
        .curves
        .iter()
        .flat_map(|curve| curve.target.curves())
        .flatten()
        .flat_map(|curve| curve.keys.iter())
        .any(|key| f64::from(key.time) > f64::from(clip.length))
    {
        return Err(invalid("a key's time is past the clip's length"));
    }
    Ok(())
}

impl CurveTarget {
    fn curves(&self) -> Vec<&Option<Curve>> {
        match self {
            CurveTarget::Translation(curves) | CurveTarget::Scale(curves) => {
                curves.iter().collect()
            }
            CurveTarget::Rotation(curves) => curves.iter().collect(),
        }
    }
}

fn next_id(len: usize) -> Result<u32, WorldError> {
    u32::try_from(len).map_err(|_| WorldError::CapacityExceeded(crate::LimitKind::Objects))
}

impl World {
    /// Stores a clip. Every curve needs a key, finite key times and values in ascending time
    /// and slopes that are not NaN; the length must be finite and not negative, and no key
    /// may sit past it.
    pub fn add_animation_clip(
        &mut self,
        clip: AnimationClip,
    ) -> Result<AnimationClipId, WorldError> {
        self.ensure_allocation_allowed()?;
        validate_clip(&clip)?;
        let id = AnimationClipId(next_id(self.animation.clips.len())?);
        self.animation.clips.push(clip);
        Ok(id)
    }

    pub fn animation_clip(&self, clip: AnimationClipId) -> Result<&AnimationClip, WorldError> {
        self.animation
            .clips
            .get(clip.0 as usize)
            .ok_or_else(|| invalid("no such clip"))
    }

    /// Stores a controller. It needs a state, a default state among them, finite state speeds
    /// and clips stored in this world.
    pub fn add_animator_controller(
        &mut self,
        controller: AnimatorController,
    ) -> Result<AnimatorControllerId, WorldError> {
        self.ensure_allocation_allowed()?;
        if controller.default_state >= controller.states.len() {
            return Err(invalid(
                "the default state is not a state of the controller",
            ));
        }
        for state in &controller.states {
            if !state.speed.is_finite() {
                return Err(invalid("a state's speed is not finite"));
            }
            if let Some(clip) = state.clip {
                self.animation_clip(clip)?;
            }
        }
        let id = AnimatorControllerId(next_id(self.animation.controllers.len())?);
        self.animation.controllers.push(controller);
        Ok(id)
    }

    /// Makes the animator play `controller` from its default state at time 0, or stops it
    /// playing when `None`. The pose is written at the next evaluation.
    pub fn set_animator_controller(
        &mut self,
        animator: ComponentHandle,
        controller: Option<AnimatorControllerId>,
    ) -> Result<(), WorldError> {
        self.require_animator(animator)?;
        let state = match controller {
            Some(id) => self.controller(id)?.default_state,
            None => 0,
        };
        let playback = self.animation.playback.entry(animator).or_default();
        playback.controller = controller;
        playback.diagnostics.clear();
        playback.enter(state, 0.0);
        Ok(())
    }

    /// Sets the animator's speed, which multiplies every state's speed; 0 pauses it.
    pub fn set_animator_speed(
        &mut self,
        animator: ComponentHandle,
        speed: f32,
    ) -> Result<(), WorldError> {
        self.require_animator(animator)?;
        if !speed.is_finite() {
            return Err(invalid("an animator's speed is not finite"));
        }
        self.animation.playback.entry(animator).or_default().speed = speed;
        Ok(())
    }

    /// The animator's speed: 1 until set.
    pub fn animator_speed(&self, animator: ComponentHandle) -> Result<f32, WorldError> {
        self.require_animator(animator)?;
        Ok(self
            .animation
            .playback
            .get(&animator)
            .map_or(1.0, |playback| playback.speed))
    }

    /// Pauses this animator without changing its speed or state time.
    pub fn pause_animator(&mut self, animator: ComponentHandle) -> Result<(), WorldError> {
        self.require_animator(animator)?;
        self.animation.playback.entry(animator).or_default().paused = true;
        Ok(())
    }

    /// Resumes this animator at its current state time.
    pub fn resume_animator(&mut self, animator: ComponentHandle) -> Result<(), WorldError> {
        self.require_animator(animator)?;
        self.animation.playback.entry(animator).or_default().paused = false;
        Ok(())
    }

    /// Enters the state of the animator's controller whose short name or full path hashes to
    /// `state_hash`, at `normalized_time` clip lengths. The next evaluation samples exactly
    /// that time; the ones after it advance from there.
    pub fn play_animator_state(
        &mut self,
        animator: ComponentHandle,
        state_hash: i32,
        normalized_time: f32,
    ) -> Result<(), WorldError> {
        self.play_state_at(animator, state_hash, StateTime::Normalized(normalized_time))
    }

    /// Enters the state whose short name or full path hashes to `state_hash` at `seconds` into
    /// it, as [`World::play_animator_state`] does at a normalized time.
    pub fn play_animator_state_in_fixed_time(
        &mut self,
        animator: ComponentHandle,
        state_hash: i32,
        seconds: f32,
    ) -> Result<(), WorldError> {
        self.play_state_at(animator, state_hash, StateTime::Seconds(seconds))
    }

    /// Whether the animator's controller has a state whose short name or full path hashes to
    /// `state_hash`; false when it plays no controller.
    pub fn animator_has_state(
        &self,
        animator: ComponentHandle,
        state_hash: i32,
    ) -> Result<bool, WorldError> {
        self.require_animator(animator)?;
        let Some(controller) = self
            .animation
            .playback
            .get(&animator)
            .and_then(|playback| playback.controller)
        else {
            return Ok(false);
        };
        Ok(self
            .controller(controller)?
            .states
            .iter()
            .any(|s| s.short_name_hash == state_hash || s.full_path_hash == state_hash))
    }

    fn play_state_at(
        &mut self,
        animator: ComponentHandle,
        state_hash: i32,
        at: StateTime,
    ) -> Result<(), WorldError> {
        self.require_animator(animator)?;
        let (StateTime::Normalized(value) | StateTime::Seconds(value)) = at;
        if !value.is_finite() {
            return Err(invalid("a state time is not finite"));
        }
        let controller = self
            .animation
            .playback
            .get(&animator)
            .and_then(|playback| playback.controller)
            .ok_or_else(|| invalid("the animator has no controller"))?;
        let states = &self.controller(controller)?.states;
        let (index, state) = states
            .iter()
            .enumerate()
            .find(|(_, s)| s.short_name_hash == state_hash || s.full_path_hash == state_hash)
            .ok_or_else(|| invalid("the animator's controller has no state with this hash"))?;
        let time = match at {
            StateTime::Normalized(value) => f64::from(value) * f64::from(self.state_length(state)?),
            StateTime::Seconds(value) => f64::from(value),
        };
        let playback = self.animation.playback.get_mut(&animator).expect("checked");
        playback.enter(index, time);
        Ok(())
    }

    /// The animator's current state, or `None` when it plays no controller.
    pub fn animator_state(
        &self,
        animator: ComponentHandle,
    ) -> Result<Option<AnimatorStateInfo>, WorldError> {
        self.require_animator(animator)?;
        let Some(playback) = self.animation.playback.get(&animator) else {
            return Ok(None);
        };
        let Some(controller) = playback.controller else {
            return Ok(None);
        };
        let state = self.controller(controller)?.states[playback.state];
        let clip = state.clip.map(|id| self.animation_clip(id)).transpose()?;
        let length = clip.map_or(0.0, |clip| clip.length);
        let normalized_time = if length > 0.0 {
            playback.time / f64::from(length)
        } else {
            0.0
        };
        Ok(Some(AnimatorStateInfo {
            short_name_hash: state.short_name_hash,
            full_path_hash: state.full_path_hash,
            clip: state.clip,
            time: playback.time,
            normalized_time,
            length,
            looping: clip.is_some_and(|clip| clip.wrap != WrapMode::Clamp),
            speed: state.speed,
        }))
    }

    /// What kept the animator's last evaluation from moving something; empty before the first
    /// evaluation and when everything the clip names was written.
    pub fn animator_diagnostics(
        &self,
        animator: ComponentHandle,
    ) -> Result<&[AnimationDiagnostic], WorldError> {
        self.require_animator(animator)?;
        Ok(self
            .animation
            .playback
            .get(&animator)
            .map_or(&[], |playback| playback.diagnostics.as_slice()))
    }

    fn controller(&self, id: AnimatorControllerId) -> Result<&AnimatorController, WorldError> {
        self.animation
            .controllers
            .get(id.0 as usize)
            .ok_or_else(|| invalid("no such controller"))
    }

    fn state_length(&self, state: &ControllerState) -> Result<f32, WorldError> {
        Ok(match state.clip {
            Some(clip) => self.animation_clip(clip)?.length,
            None => 0.0,
        })
    }

    fn require_animator(&self, animator: ComponentHandle) -> Result<(), WorldError> {
        match self.component(animator)?.desc {
            ComponentDesc::Animator { .. } => Ok(()),
            _ => Err(WorldError::InvalidComponent(ComponentError::KindMismatch)),
        }
    }
}
