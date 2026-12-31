use glam::Mat4;

use super::{GltfNode, GltfScene};

#[derive(Clone, Debug)]
pub(super) struct SceneTraversal {
    // Only mesh placements expand. Children always inherit the original node world.
    pub(super) instance_worlds: Vec<Vec<Mat4>>,
    pub(super) order: Vec<usize>,
    pub(super) root_ranges: Vec<std::ops::Range<usize>>,
}

impl SceneTraversal {
    pub(super) fn placements<'a>(
        &'a self,
        nodes: &'a [GltfNode],
        worlds: &'a [Mat4],
        indices: impl Iterator<Item = usize>,
    ) -> impl Iterator<Item = (usize, Mat4)> {
        indices
            .filter_map(move |index| {
                let mesh = nodes[index].mesh?;
                let transforms = match self.instance_worlds[index].as_slice() {
                    [] => std::slice::from_ref(&worlds[index]),
                    instances => instances,
                };
                Some((mesh, transforms))
            })
            .flat_map(|(mesh, transforms)| transforms.iter().map(move |&world| (mesh, world)))
    }

    pub(super) fn nodes<'a>(&'a self, scene: &'a GltfScene) -> impl Iterator<Item = usize> + 'a {
        scene.roots.iter().flat_map(|&root| {
            let range = &self.root_ranges[root];
            self.order[range.clone()].iter().copied()
        })
    }
}
