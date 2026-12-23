//! The frame id of each renderer of the snapshot, kept across updates.
//!
//! The world lists renderers in the order the walk met them, so a renderer joining or leaving
//! early renumbers every later one. The program's list replay compares draws by renderer id, so ids
//! taken from the table index would turn every list after the change into a miss. A renderer keeps
//! the id it was first given for as long as the snapshot lists its component.

use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};
use worldrunner_render_program::ids::RendererId;
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::RendererView;

#[derive(Default)]
pub(in crate::offscreen) struct RendererIds {
    by_component: FxHashMap<ComponentHandle, u64>,
    /// The id of each entry of the snapshot's renderer table, for the update in progress.
    by_index: Vec<RendererId>,
    /// Ids no renderer held at the start of the update, lowest first.
    free: BTreeSet<u64>,
    next: u64,
    /// Ids given to a component the table listed twice. Nothing keeps them, so the next update
    /// frees them.
    spare: Vec<u64>,
    listed: FxHashSet<ComponentHandle>,
    departed: Vec<u64>,
}

impl RendererIds {
    /// Names every renderer of `views` for one update. An id whose component is not listed is
    /// freed after the update's names are given, so no renderer of the update takes it.
    pub(super) fn begin(&mut self, views: &[RendererView]) {
        self.free.extend(self.spare.drain(..));
        self.listed.clear();
        self.listed.extend(views.iter().map(|view| view.component));
        let (listed, departed) = (&self.listed, &mut self.departed);
        self.by_component.retain(|component, id| {
            let kept = listed.contains(component);
            if !kept {
                departed.push(*id);
            }
            kept
        });
        self.by_index.clear();
        self.listed.clear();
        for view in views {
            let first = self.listed.insert(view.component);
            let id = match self.by_component.get(&view.component) {
                Some(id) if first => *id,
                _ => {
                    let id = self.take();
                    if first {
                        self.by_component.insert(view.component, id);
                    } else {
                        self.spare.push(id);
                    }
                    id
                }
            };
            self.by_index.push(RendererId(id));
        }
        self.free.extend(self.departed.drain(..));
    }

    /// The id of renderer `index` of the snapshot's table.
    pub(in crate::offscreen) fn of(&self, index: usize) -> RendererId {
        self.by_index[index]
    }

    /// The id of renderer `index` of the table, when the table has one.
    pub(in crate::offscreen) fn get(&self, index: usize) -> Option<RendererId> {
        self.by_index.get(index).copied()
    }

    fn take(&mut self) -> u64 {
        self.free.pop_first().unwrap_or_else(|| {
            let id = self.next;
            self.next += 1;
            id
        })
    }
}
