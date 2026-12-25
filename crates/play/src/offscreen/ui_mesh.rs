//! Mesh channel packing for authored generated geometry; inputs use the native UV convention.
use std::hash::{DefaultHasher, Hash, Hasher};

use worldrunner_disunity_runtime::{MeshChannel, MeshChannels, MeshRange};
use worldrunner_world_simulation::graphics::{GeneratedColour, UiExtraUv, UiGeometry};

#[derive(Default)]
pub(super) struct UiVertices {
    pub(super) count: u32,
    positions: Vec<f32>,
    normals: Vec<f32>,
    colours: Vec<f32>,
    uv0: Vec<f32>,
    uv1: Vec<f32>,
}

impl UiVertices {
    pub(super) fn push_native(
        &mut self,
        position: [f32; 3],
        colour: [f32; 4],
        [u, v]: [f32; 2],
        extra: UiExtraUv,
    ) {
        self.count += 1;
        self.positions.extend(position);
        self.colours.extend(colour);
        self.uv0.extend([u, v, extra.uv0_zw[0], extra.uv0_zw[1]]);
        self.uv1.extend(extra.uv1);
    }

    pub(super) fn finish(
        self,
        generation: u64,
        indices: Vec<u32>,
        ranges: Vec<MeshRange>,
    ) -> MeshChannels {
        let channels = [
            (0, 3, self.positions),
            (1, 3, self.normals),
            (3, 4, self.colours),
            (4, 4, self.uv0),
            (5, 4, self.uv1),
        ];
        MeshChannels {
            generation,
            vertex_count: self.count,
            channels: channels
                .into_iter()
                .filter(|(_, _, data)| !data.is_empty())
                .map(|(number, dimension, data)| MeshChannel {
                    number,
                    dimension,
                    data,
                })
                .collect(),
            indices,
            ranges,
        }
    }

    pub(super) fn generation(&self, indices: &[u32]) -> u64 {
        let mut hash = DefaultHasher::new();
        for value in self
            .positions
            .iter()
            .chain(&self.colours)
            .chain(&self.uv0)
            .chain(&self.uv1)
        {
            value.to_bits().hash(&mut hash);
        }
        indices.hash(&mut hash);
        hash.finish().max(1)
    }
}

/// Modulate in gamma space, then decode RGB once. The alpha product stays linear.
pub(super) fn canvas_colour_to_linear(vertex: [f32; 4], tint: [f32; 4]) -> [f32; 4] {
    let colour = modulate(vertex, tint);
    let decode = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    [
        decode(colour[0]),
        decode(colour[1]),
        decode(colour[2]),
        colour[3],
    ]
}

/// Vertex colour times the renderer tint, bounded to what the renderer accepts.
fn modulate(vertex: [f32; 4], tint: [f32; 4]) -> [f32; 4] {
    worldrunner_world_simulation::ui::tint::modulate(tint, vertex)
}

pub(super) fn generated_generation(
    geometry: &UiGeometry,
    tint: [f32; 4],
    colour: GeneratedColour,
) -> u64 {
    let mut hash = DefaultHasher::new();
    geometry.fingerprint().hash(&mut hash);
    tint.map(f32::to_bits).hash(&mut hash);
    colour.hash(&mut hash);
    hash.finish().max(1)
}

pub(super) fn generated_channels(
    geometry: &UiGeometry,
    tint: [f32; 4],
    colour: GeneratedColour,
    generation: u64,
) -> Result<MeshChannels, String> {
    let mut vertices = UiVertices::default();
    for v in geometry.vertices() {
        let colour = match colour {
            GeneratedColour::CanvasGamma => canvas_colour_to_linear(v.color, tint),
            GeneratedColour::Linear => modulate(v.color, tint),
        };
        vertices.push_native(v.position, colour, v.uv, v.extra_uv);
        vertices.normals.extend(v.normal);
    }
    let indices = geometry.indices().to_vec();
    let count = u32::try_from(indices.len())
        .map_err(|_| "the mesh index count does not fit in u32".to_owned())?;
    Ok(vertices.finish(
        generation,
        indices,
        vec![MeshRange {
            start: 0,
            count,
            base_vertex: 0,
            topology: 0,
        }],
    ))
}
