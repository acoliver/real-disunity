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
    // Only groups built from UV derivatives participate in sign selection.
    sum: Option<DVec3>,
    next: Option<u32>,
    /// Triangle index, in the input, that first contributed
    /// this frame. Names the triangle when the quantized frame fails.
    triangle: usize,
}

impl Group {
    fn direction(&self) -> Vec3 {
        self.sum
            .and_then(DVec3::try_normalize)
            .map_or(self.frame.direction, DVec3::as_vec3)
    }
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
        area: Option<f64>,
        triangle: usize,
        budget: &mut Budget,
    ) -> Result<u32, GltfError> {
        let weighted = area.map(|weight| frame.direction.as_dvec3() * weight);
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
                if let (Some(sum), Some(delta)) = (&mut group.sum, weighted) {
                    *sum += delta;
                }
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

    // A corner can have several valid groups of either sign. Give it one
    // vote per sign and keep the smallest final direction for each sign.
    fn choices(&self, source: u32) -> [Option<u32>; 2] {
        let mut choices: [Option<(u32, [f32; 3])>; 2] = [None; 2];
        let mut cursor = Some(source);
        while let Some(index) = cursor {
            let Some(group) = &self.frames[index as usize] else {
                break;
            };
            cursor = group.next;
            if group.sum.is_none() {
                continue;
            }
            let best = &mut choices[usize::from(group.frame.negative)];
            let direction = group.direction().to_array();
            if best.is_none_or(|(_, prior)| direction < prior) {
                *best = Some((index, direction));
            }
        }
        choices.map(|choice| choice.map(|(index, _)| index))
    }

    fn resolve_collapsed(
        &mut self,
        tri: &mut [u32; 3],
        triangle: usize,
        normals: &Normals<'_>,
        vertices: &mut Budget,
    ) -> Result<(), GltfError> {
        let choices = tri.map(|source| self.choices(source));
        let votes = |sign: usize| choices.iter().filter(|pair| pair[sign].is_some()).count();
        let negative = votes(1) > votes(0);
        for (index, pair) in tri.iter_mut().zip(choices) {
            if let Some(selected) = pair[usize::from(negative)] {
                *index = selected;
            } else {
                let normal = normals.direction(*index as usize);
                let mut fallback = Frame::at(normal, DVec3::ZERO, DVec3::ZERO);
                fallback.negative = negative;
                *index = self.vertex(*index, fallback, None, triangle, vertices)?;
            }
        }
        Ok(())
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
    let count = inputs.positions.len();
    let linear = inputs.transform.linear();
    if inputs.normals.len() != count || inputs.uv.len() != count || !linear.is_finite() {
        return Err(GltfError::invalid("invalid tangent inputs"));
    }
    let mut groups = Groups {
        frames: vertices.collect(count, std::iter::repeat_with(|| None).take(count))?,
        splits: Vec::new(),
    };
    let (triangles, remainder) = indices.as_chunks_mut::<3>();
    if !remainder.is_empty() {
        return Err(GltfError::invalid("incomplete tangent triangle"));
    }
    // Fix seam assignment and summation order before rewriting any indices.
    let mut order = index_budget.collect(triangles.len(), 0..triangles.len())?;
    order.sort_unstable_by_key(|&i| (triangles[i], i));
    let linear = (!inputs.transform.is_singular()).then_some(linear);
    let mut deferred = 0;
    for i in 0..order.len() {
        let triangle = order[i];
        let tri = &mut triangles[triangle];
        let Some((tangent, bitangent, area)) = derivatives(&inputs, *tri, linear)? else {
            // Reuse the consumed prefix for faces that need the final groups.
            order[deferred] = triangle;
            deferred += 1;
            continue;
        };
        for index in tri {
            let normal = inputs.normals.direction(*index as usize);
            let frame = Frame::at(normal, tangent, bitangent);
            *index = groups.vertex(*index, frame, Some(area), triangle, vertices)?;
        }
    }
    for &triangle in &order[..deferred] {
        groups.resolve_collapsed(
            &mut triangles[triangle],
            triangle,
            &inputs.normals,
            vertices,
        )?;
    }
    finish(inputs, groups, vertices)
}

fn finish(inputs: Inputs<'_>, groups: Groups, vertices: &Budget) -> Result<Tangents, GltfError> {
    let Inputs {
        normals,
        scope,
        space,
        ..
    } = inputs;
    let count = normals.len();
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
                        direction: g.direction(),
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

fn derivatives(
    inputs: &Inputs<'_>,
    tri: [u32; 3],
    linear: Option<DMat2>,
) -> Result<Option<(DVec3, DVec3, f64)>, GltfError> {
    let indices = tri.map(|i| i as usize);
    if indices.iter().any(|&i| i >= inputs.positions.len()) {
        return Err(invalid_index());
    }
    let Some(linear) = linear else {
        return Ok(None);
    };
    let coords = indices.map(|i| inputs.uv[i]);
    // Subtracting even in f64 can turn collinear f32 coordinates into a
    // nonzero determinant. Compute the orientation on the original points.
    let det = source_cross(coords.map(|[u, v]| Vec3::new(u, v, 0.0))).z;
    if det == 0.0 {
        return Ok(None);
    }
    let points = indices.map(|i| inputs.positions[i]);
    let [a, b, c] = coords.map(|p| DVec2::from_array(p.map(f64::from)));
    let uv = [b - a, c - a];
    let sign = det.signum() * linear.determinant().signum();
    // Convert only after combining the exact position edges. Rounding them
    // independently can erase the small difference that sets the direction.
    let (tangent, bitangent) =
        source_derivative_numerators(points, uv.map(|d| (linear * d).to_array()));
    Ok(Some((
        tangent * sign,
        bitangent * sign,
        source_cross(points).length(),
    )))
}
