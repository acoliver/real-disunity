use glam::{DVec3, Vec2, Vec3};

use super::{GltfError, limits::Budget};

// A fixed reference prevents chained small rotations from merging distinct seams.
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
    sum: DVec3,
    next: Option<u32>,
}

struct Groups {
    frames: Vec<Option<Group>>,
    // Entry k identifies the source vertex of appended vertex original_count + k.
    splits: Vec<usize>,
}

impl Groups {
    fn vertex(
        &mut self,
        source: u32,
        frame: Frame,
        area: f64,
        budget: &mut Budget,
    ) -> Result<u32, GltfError> {
        let weighted = frame.direction.as_dvec3() * area;
        let mut current = source;
        loop {
            let slot = &mut self.frames[current as usize];
            let Some(group) = slot else {
                *slot = Some(Group {
                    frame,
                    sum: weighted,
                    next: None,
                });
                return Ok(current);
            };
            if group.frame.compatible(&frame) {
                group.sum += weighted;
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
        self.frames.push(Some(Group {
            frame,
            sum: weighted,
            next: None,
        }));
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
    // Use source vertex triples to fix both seam assignment and summation order.
    let mut order: Vec<_> = (0..indices.len()).step_by(3).collect();
    order.sort_unstable_by_key(|&i| [indices[i], indices[i + 1], indices[i + 2]]);
    for start in order {
        let tri = &mut indices[start..start + 3];
        let corners = [tri[0], tri[1], tri[2]].map(|i| i as usize);
        let points = corners.map(|i| positions[i]);
        let uvs = corners.map(|i| map_uv(Vec2::from_array(uv[i])));
        let (tangent, bitangent) = derivatives(points, uvs);
        let [origin, p1, p2] = points.map(Vec3::as_dvec3);
        let area = (p1 - origin).cross(p2 - origin).length();
        for index in tri {
            let frame = Frame::at(normals[*index as usize], tangent, bitangent);
            *index = groups.vertex(*index, frame, area, budget)?;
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
                    |g| Frame {
                        direction: g
                            .sum
                            .try_normalize()
                            .map_or(g.frame.direction, DVec3::as_vec3),
                        negative: g.frame.negative,
                    },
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
