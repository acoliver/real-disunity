use glam::{Vec2, Vec3};

use super::{GltfError, limits::Budget};

// A group keeps its first frame as the reference so a run of small rotations
// cannot merge two corners whose tangents point in different directions.
const FRAME_COS_THRESHOLD: f32 = 0.996_194_7; // cosine of five degrees

struct Frame {
    direction: Vec3,
    negative: bool,
}

impl Frame {
    fn at(normal: Vec3, tangent: Vec3, bitangent: Vec3) -> Self {
        let n = normal.try_normalize().unwrap_or(Vec3::Z);
        let direction = (tangent - n * n.dot(tangent))
            .try_normalize()
            .unwrap_or_else(|| n.any_orthonormal_vector());
        Self {
            direction,
            negative: n.cross(direction).dot(bitangent) < 0.0,
        }
    }

    fn compatible(&self, other: &Self) -> bool {
        self.negative == other.negative
            && self.direction.dot(other.direction) >= FRAME_COS_THRESHOLD
    }

    fn xyzw(&self) -> [f32; 4] {
        self.direction
            .extend(if self.negative { -1.0 } else { 1.0 })
            .to_array()
    }
}

struct Group {
    frame: Frame,
    next: Option<u32>,
}

struct Groups {
    frames: Vec<Option<Group>>,
    // Entry k identifies the source vertex of appended vertex original_count + k.
    splits: Vec<usize>,
}

impl Groups {
    fn vertex(&mut self, source: u32, frame: Frame, budget: &mut Budget) -> Result<u32, GltfError> {
        let mut current = source;
        loop {
            let slot = &mut self.frames[current as usize];
            let Some(group) = slot else {
                *slot = Some(Group { frame, next: None });
                return Ok(current);
            };
            if group.frame.compatible(&frame) {
                return Ok(current);
            }
            if let Some(next) = group.next {
                current = next;
            } else {
                break;
            }
        }
        budget.charge(1)?;
        let next = u32::try_from(self.frames.len()).map_err(|_| budget.error())?;
        self.frames[current as usize]
            .as_mut()
            .expect("visited group")
            .next = Some(next);
        self.splits.push(source as usize);
        self.frames.push(Some(Group { frame, next: None }));
        Ok(next)
    }
}

pub(super) struct Tangents {
    pub frames: Vec<[f32; 4]>,
    pub splits: Vec<usize>,
}

pub(super) fn generate(
    positions: &[Vec3],
    normals: &[Vec3],
    uv: &[[f32; 2]],
    indices: &mut [u32],
    map_uv: impl Fn(Vec2) -> Vec2,
    budget: &mut Budget,
) -> Result<Tangents, GltfError> {
    let mut groups = Groups {
        frames: std::iter::repeat_with(|| None)
            .take(positions.len())
            .collect(),
        splits: Vec::new(),
    };
    for tri in indices.chunks_exact_mut(3) {
        let corners = [tri[0], tri[1], tri[2]].map(|i| i as usize);
        let points = corners.map(|i| positions[i]);
        let uvs = corners.map(|i| map_uv(Vec2::from_array(uv[i])));
        let (t, b) = derivatives(points, uvs);
        for index in tri {
            let frame = Frame::at(normals[*index as usize], t, b);
            *index = groups.vertex(*index, frame, budget)?;
        }
    }
    let frames = groups
        .frames
        .into_iter()
        .enumerate()
        .map(|(i, group)| {
            group
                .map_or_else(
                    || Frame::at(normals[i], Vec3::ZERO, Vec3::ZERO),
                    |g| g.frame,
                )
                .xyzw()
        })
        .collect();
    Ok(Tangents {
        frames,
        splits: groups.splits,
    })
}

fn derivatives([origin, p1, p2]: [Vec3; 3], [uv, uv1, uv2]: [Vec2; 3]) -> (Vec3, Vec3) {
    let (d1, d2) = (uv1 - uv, uv2 - uv);
    let det = d1.perp_dot(d2);
    // Degenerate UVs have no directional derivative. Only the sign of the
    // determinant matters once the projected directions are normalized.
    if det == 0.0 {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let (e1, e2) = (p1 - origin, p2 - origin);
    (
        (e1 * d2.y - e2 * d1.y) * det.signum(),
        (e2 * d1.x - e1 * d2.x) * det.signum(),
    )
}
