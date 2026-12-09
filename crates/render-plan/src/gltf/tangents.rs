use glam::{DMat2, DVec2, DVec3, Vec3};

use crate::SceneVertex;

use super::{
    GltfError, GltfSpace, GltfTextureTransform,
    geometry::{
        position_predicate::{source_cross, source_derivative_numerators},
        quantize, quantized_normal,
    },
    limits::Budget,
};

// A fixed reference prevents chained small rotations from merging distinct seams.
const FRAME_COS_THRESHOLD: f32 = 0.996_194_7; // cosine of five degrees

#[derive(Clone, Copy)]
struct Frame {
    direction: Vec3,
    negative: bool,
}

impl Frame {
    fn at(normal: Vec3, tangent: DVec3, bitangent: DVec3) -> Self {
        let n = normal
            .as_dvec3()
            .try_normalize()
            .expect("tangent generation receives validated nonzero finite normals");
        let direction = (tangent - n * n.dot(tangent))
            .try_normalize()
            .unwrap_or_else(|| n.any_orthonormal_vector());
        Self {
            direction: direction.as_vec3(),
            negative: n.cross(direction).dot(bitangent) < 0.0,
        }
    }

    fn compatible(&self, other: &Self) -> bool {
        self.negative == other.negative
            && self.direction.dot(other.direction) >= FRAME_COS_THRESHOLD
    }
}

struct Group {
    frame: Frame,
    sum: DVec3,
    next: Option<u32>,
    /// Triangle index, in the input, that first contributed
    /// this frame. Names the triangle when the quantized frame fails.
    triangle: usize,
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
        triangle: usize,
        budget: &mut Budget,
    ) -> Result<u32, GltfError> {
        let weighted = frame.direction.as_dvec3() * area;
        let mut current = source;
        loop {
            let slot = self
                .frames
                .get_mut(current as usize)
                .ok_or_else(invalid_index)?;
            let Some(group) = slot else {
                *slot = Some(Group {
                    frame,
                    sum: weighted,
                    next: None,
                    triangle,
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
        self.frames
            .get_mut(current as usize)
            .and_then(Option::as_mut)
            .ok_or_else(invalid_index)?
            .next = Some(next);
        reserve_split(&mut self.frames, budget)?;
        reserve_split(&mut self.splits, budget)?;
        self.splits.push(source as usize);
        self.frames.push(Some(Group {
            frame,
            sum: weighted,
            next: None,
            triangle,
        }));
        Ok(next)
    }
}

pub(super) struct Tangents {
    /// Frames already mapped into scene space, quantized and checked against
    /// the shared scene predicate.
    pub frames: Vec<[i64; 4]>,
    pub splits: Vec<usize>,
}

fn invalid_index() -> GltfError {
    GltfError::invalid("tangent index exceeds its vertex stream")
}

fn reserve_split<T>(values: &mut Vec<T>, budget: &Budget) -> Result<(), GltfError> {
    if values.len() == values.capacity() {
        let increment = values
            .len()
            .max(1)
            .min(budget.remaining().saturating_add(1));
        budget.reserve(values, increment)?;
    }
    Ok(())
}

pub(super) enum Normals<'a> {
    Raw(&'a [Vec3]),
    Packed(&'a [SceneVertex], GltfSpace),
}

impl Normals<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Raw(v) => v.len(),
            Self::Packed(v, _) => v.len(),
        }
    }

    fn direction(&self, i: usize) -> Vec3 {
        match self {
            Self::Raw(v) => v[i],
            Self::Packed(v, space) => {
                let n = (glam::I64Vec3::from_array(v[i].normal_micro).as_dvec3() / 1_000_000.0)
                    .as_vec3();
                match space {
                    GltfSpace::Authored => n,
                    GltfSpace::EngineScene => Vec3::new(n.x, n.z, -n.y),
                }
            }
        }
    }

    fn packed(&self, i: usize, space: GltfSpace) -> Result<[i64; 3], GltfError> {
        match self {
            Self::Raw(v) => quantized_normal(space, v[i]),
            Self::Packed(v, _) => Ok(v[i].normal_micro),
        }
    }
}

pub(super) struct Inputs<'a> {
    pub positions: &'a [Vec3],
    pub normals: Normals<'a>,
    pub uv: &'a [[f32; 2]],
    pub transform: GltfTextureTransform,
    pub scope: super::FrameScope,
    pub space: GltfSpace,
}

pub(super) fn generate(
    inputs: Inputs<'_>,
    indices: &mut [u32],
    vertices: &mut Budget,
    index_budget: &Budget,
) -> Result<Tangents, GltfError> {
    let Inputs {
        positions,
        normals,
        uv,
        transform,
        scope,
        space,
    } = inputs;
    let count = positions.len();
    let linear = transform.linear();
    if normals.len() != count || uv.len() != count || !linear.is_finite() {
        return Err(GltfError::invalid("invalid tangent inputs"));
    }
    let linear = (!transform.is_singular()).then_some(linear);
    let mut groups = Groups {
        frames: vertices.collect(count, std::iter::repeat_with(|| None).take(count))?,
        splits: Vec::new(),
    };
    // Use source vertex triples to fix both seam assignment and summation order.
    let (triangles, remainder) = indices.as_chunks_mut::<3>();
    if !remainder.is_empty() {
        return Err(GltfError::invalid("incomplete tangent triangle"));
    }
    let mut order = index_budget.collect(
        triangles.len(),
        triangles
            .iter_mut()
            .enumerate()
            .map(|(i, tri)| (*tri, i, tri)),
    )?;
    order.sort_unstable_by_key(|&(key, i, _)| (key, i));
    for (key, triangle, tri) in order {
        let [a, b, c] = key.map(|i| i as usize);
        let point = |i| positions.get(i).copied().ok_or_else(invalid_index);
        let tex = |i| {
            uv.get(i)
                .copied()
                .map(|p: [f32; 2]| DVec2::from_array(p.map(f64::from)))
                .ok_or_else(invalid_index)
        };
        let points = [point(a)?, point(b)?, point(c)?];
        let origin_uv = tex(a)?;
        let uv_edges = [tex(b)? - origin_uv, tex(c)? - origin_uv];
        let (tangent, bitangent) = derivatives(points, uv_edges, linear);
        let area = source_cross(points).length();
        for index in tri {
            let normal = normals.direction(*index as usize);
            *index = groups.vertex(
                *index,
                Frame::at(normal, tangent, bitangent),
                area,
                triangle,
                vertices,
            )?;
        }
    }
    let total = groups.frames.len();
    let frames = vertices.try_collect(
        total,
        groups.frames.into_iter().enumerate().map(|(i, group)| {
            let source = if i < count {
                i
            } else {
                groups.splits[i - count]
            };
            let normal = normals.direction(source);
            let (frame, triangle) = match group {
                Some(g) => (
                    Frame {
                        direction: g
                            .sum
                            .try_normalize()
                            .map_or(g.frame.direction, DVec3::as_vec3),
                        negative: g.frame.negative,
                    },
                    Some(g.triangle),
                ),
                // A vertex no triangle reached has no directional derivative
                // to keep; its frame comes from any orthonormal vector.
                None => (Frame::at(normal, DVec3::ZERO, DVec3::ZERO), None),
            };
            validated(
                frame,
                normals.packed(source, space),
                triangle,
                source,
                scope,
                space,
            )
        }),
    )?;
    Ok(Tangents {
        frames,
        splits: groups.splits,
    })
}

/// Maps a frame into scene space, quantizes it once and checks the result
/// against the shared scene predicate.
fn validated(
    frame: Frame,
    normal: Result<[i64; 3], GltfError>,
    triangle: Option<usize>,
    vertex: usize,
    scope: super::FrameScope,
    space: GltfSpace,
) -> Result<[i64; 4], GltfError> {
    let error = || GltfError::InvalidTangentFrame {
        mesh: scope.mesh,
        primitive: scope.primitive,
        vertex,
        triangle,
    };
    let mut tangent = quantize(
        space
            .direction(frame.direction)
            .extend(if frame.negative { -1.0 } else { 1.0 })
            .to_array(),
        1_000_000.0,
    )
    .map_err(|_| error())?;
    let normal = normal.map_err(|_| error())?;
    if !SceneVertex::tangent_frame_is_valid(normal, tangent) {
        return Err(error());
    }
    // Group and validate with +V signs. After validation, flip W to the exporter
    // convention (bitangent toward decreasing V). Flip every corner, including
    // fallbacks, to preserve uniform W on triangles that share a frame.
    tangent[3] = -tangent[3];
    Ok(tangent)
}

fn derivatives(points: [Vec3; 3], uv: [DVec2; 2], linear: Option<DMat2>) -> (DVec3, DVec3) {
    let det = uv[0].perp_dot(uv[1]);
    // A singular mapping has no directional derivative. For a nonsingular
    // mapping only the orientation of its determinant survives normalization.
    let Some(linear) = linear.filter(|_| det != 0.0) else {
        return (DVec3::ZERO, DVec3::ZERO);
    };
    let sign = det.signum() * linear.determinant().signum();
    // Convert only after combining the exact position edges. Rounding them
    // independently can erase the small difference that sets the direction.
    let (tangent, bitangent) =
        source_derivative_numerators(points, uv.map(|d| (linear * d).to_array()));
    (tangent * sign, bitangent * sign)
}
