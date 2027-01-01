//! The once-a-frame evaluation of every playing animator.

use std::collections::BTreeMap;

use super::{AnimationClip, AnimationDiagnostic, Playback, sample};
use crate::{
    ComponentDesc, ComponentError, ComponentHandle, LocalTransform, ObjectHandle, World, WorldError,
};

/// The local transforms one animator writes, by object, and what it could not write.
struct Pose {
    writes: BTreeMap<ObjectHandle, LocalTransform>,
    diagnostics: Vec<AnimationDiagnostic>,
}

impl World {
    /// Advances and samples every enabled animator on an active object that plays a
    /// controller, and writes the sampled poses. Playback of a component that no longer exists
    /// is dropped.
    pub(crate) fn evaluate_animators(&mut self) -> Result<(), WorldError> {
        let delta = self.clock.delta.seconds();
        let animators: Vec<ComponentHandle> = self.animation.playback.keys().copied().collect();
        for animator in animators {
            let Ok(component) = self.component(animator) else {
                self.animation.playback.remove(&animator);
                continue;
            };
            let object = component.object;
            let ComponentDesc::Animator { enabled } = &component.desc else {
                return Err(WorldError::InvalidComponent(ComponentError::KindMismatch));
            };
            if !*enabled
                || self.lifetime.components.contains(&animator)
                || !self.active_in_hierarchy(object)?
            {
                continue;
            }
            self.evaluate_animator(animator, object, delta)?;
        }
        Ok(())
    }

    fn evaluate_animator(
        &mut self,
        animator: ComponentHandle,
        object: ObjectHandle,
        delta: f64,
    ) -> Result<(), WorldError> {
        let playback =
            self.animation
                .playback
                .get(&animator)
                .ok_or(WorldError::InvalidComponent(
                    ComponentError::InvalidAnimation("the animator has no playback"),
                ))?;
        let Some(controller) = playback.controller else {
            return Ok(());
        };
        let state = self.animation.controllers[controller.0 as usize].states[playback.state];
        let time = if playback.hold || playback.paused {
            playback.time
        } else {
            playback.time + delta * f64::from(playback.speed) * f64::from(state.speed)
        };
        let pose = match state.clip {
            Some(clip) => self.pose(object, &self.animation.clips[clip.0 as usize], time)?,
            None => Pose {
                writes: BTreeMap::new(),
                diagnostics: vec![AnimationDiagnostic::NoClip],
            },
        };
        let playback: &mut Playback =
            self.animation
                .playback
                .get_mut(&animator)
                .ok_or(WorldError::InvalidComponent(
                    ComponentError::InvalidAnimation("the animator has no playback"),
                ))?;
        playback.time = time;
        playback.hold = false;
        playback.diagnostics = pose.diagnostics;
        for (target, value) in pose.writes {
            self.set_local_transform(target, value)?;
        }
        Ok(())
    }

    /// The pose `clip` gives the objects below `root` at state time `time`.
    fn pose(
        &self,
        root: ObjectHandle,
        clip: &AnimationClip,
        time: f64,
    ) -> Result<Pose, WorldError> {
        let local = clip.local_time(time);
        let mut pose = Pose {
            writes: BTreeMap::new(),
            diagnostics: (clip.unsupported.iter().cloned())
                .map(AnimationDiagnostic::UnsupportedCurve)
                .collect(),
        };
        for curve in &clip.curves {
            let Some(target) = self.find_path(root, &curve.path) else {
                let missing = AnimationDiagnostic::UnresolvedPath(curve.path.clone());
                if !pose.diagnostics.contains(&missing) {
                    pose.diagnostics.push(missing);
                }
                continue;
            };
            let value = if let Some(value) = pose.writes.get_mut(&target) {
                value
            } else {
                let value = self.local_transform(target)?;
                pose.writes.entry(target).or_insert(value)
            };
            if !sample::apply(&curve.target, local, value) {
                let flat = AnimationDiagnostic::DegenerateRotation(curve.path.clone());
                pose.diagnostics.push(flat);
            }
        }
        Ok(pose)
    }

    /// The object at `path` below `root`: each `/`-separated name is the first child, in child
    /// order, with that name. The empty path is `root`.
    fn find_path(&self, root: ObjectHandle, path: &str) -> Option<ObjectHandle> {
        if path.is_empty() {
            return Some(root);
        }
        path.split('/').try_fold(root, |parent, name| {
            let children = &self.live_object(parent).ok()?.children;
            children
                .iter()
                .copied()
                .find(|&child| self.object_name(child).is_ok_and(|own| own == name))
        })
    }
}
