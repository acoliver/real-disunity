use super::{Kind, Primitive};
use crate::{SceneMesh, SceneMeshLod, SceneValidationError, SceneVertex};

const LATITUDES: u32 = 16;
const LONGITUDES: u32 = 32;
const FACE_SEGMENTS: u32 = 4;
const MICRO: f64 = 1_000_000.0;

#[derive(Default)]
struct Builder {
    vertices: Vec<SceneVertex>,
    indices: Vec<u32>,
}

impl Builder {
    fn vertex(&mut self, position: [f64; 3], normal: [f64; 3], uv: [f64; 2]) -> u32 {
        let index = u32::try_from(self.vertices.len()).expect("primitive vertex count fits u32");
        self.vertices.push(SceneVertex {
            tangent_micro: None,
            position_millimeters: glam::DVec3::from_array(position)
                .round()
                .as_i64vec3()
                .to_array(),
            normal_micro: (glam::DVec3::from_array(normal) * MICRO)
                .round()
                .as_i64vec3()
                .to_array(),
            texcoord_micro: (glam::DVec2::from_array(uv) * MICRO)
                .round()
                .as_i64vec2()
                .to_array(),
        });
        index
    }

    fn triangle(&mut self, a: u32, b: u32, c: u32) {
        let vertices = [a, b, c].map(|index| &self.vertices[index as usize]);
        let [first, second, third] =
            vertices.map(|v| glam::I64Vec3::from_array(v.position_millimeters).as_dvec3());
        let normal = (second - first).cross(third - first);
        if normal.length_squared() == 0.0 {
            return;
        }
        let outward = vertices
            .iter()
            .map(|v| glam::I64Vec3::from_array(v.normal_micro).as_dvec3())
            .sum::<glam::DVec3>();
        if normal.dot(outward) < 0.0 {
            self.indices.extend_from_slice(&[a, c, b]);
        } else {
            self.indices.extend_from_slice(&[a, b, c]);
        }
    }
}

/// Creates one validated zero-based CPU mesh for the requested primitive.
pub fn mesh(primitive: Primitive) -> Result<SceneMesh, SceneValidationError> {
    if primitive.size.iter().any(|extent| *extent <= 0) {
        return Err(SceneValidationError::UnsupportedInput {
            part: "primitive dimensions must be positive",
        });
    }
    let half = primitive.size.map(|extent| f64::from(extent) * 0.5);
    let mut builder = Builder::default();
    match primitive.kind {
        Kind::Box => box_mesh(&mut builder, half, 0.0),
        Kind::BevelBox => box_mesh(
            &mut builder,
            half,
            half.into_iter().fold(f64::INFINITY, f64::min) * 0.12,
        ),
        Kind::Sphere => sphere(&mut builder, half),
        Kind::Cylinder => cylinder(&mut builder, half),
    }
    SceneMesh::new(vec![SceneMeshLod::new(
        0,
        builder.vertices,
        builder.indices,
        None,
    )?])
}

fn box_mesh(builder: &mut Builder, half: [f64; 3], bevel: f64) {
    for axis in 0..3 {
        let horizontal = (axis + 1) % 3;
        let vertical = (axis + 2) % 3;
        for sign in [-1.0, 1.0] {
            let start =
                u32::try_from(builder.vertices.len()).expect("primitive vertex count fits u32");
            for row in 0..=FACE_SEGMENTS {
                for column in 0..=FACE_SEGMENTS {
                    let mut point = [0.0; 3];
                    point[axis] = sign * half[axis];
                    point[horizontal] = (f64::from(column) / f64::from(FACE_SEGMENTS) * 2.0 - 1.0)
                        * half[horizontal];
                    point[vertical] =
                        (f64::from(row) / f64::from(FACE_SEGMENTS) * 2.0 - 1.0) * half[vertical];
                    let (position, normal) = rounded_point(point, half, bevel, axis, sign);
                    builder.vertex(
                        position,
                        normal,
                        [
                            f64::from(column) / f64::from(FACE_SEGMENTS),
                            f64::from(row) / f64::from(FACE_SEGMENTS),
                        ],
                    );
                }
            }
            for row in 0..FACE_SEGMENTS {
                for column in 0..FACE_SEGMENTS {
                    let a = start + (row * (FACE_SEGMENTS + 1) + column);
                    let b = a + 1;
                    let d = a + (FACE_SEGMENTS + 1);
                    let c = d + 1;
                    builder.triangle(a, b, c);
                    builder.triangle(a, c, d);
                }
            }
        }
    }
}

fn rounded_point(
    point: [f64; 3],
    half: [f64; 3],
    bevel: f64,
    face_axis: usize,
    face_sign: f64,
) -> ([f64; 3], [f64; 3]) {
    if bevel == 0.0 {
        let normal = std::array::from_fn(|index| if index == face_axis { face_sign } else { 0.0 });
        return (point, normal);
    }
    let core = half.map(|extent| extent - bevel);
    let clamp: [f64; 3] = std::array::from_fn(|axis| point[axis].clamp(-core[axis], core[axis]));
    let offset = std::array::from_fn(|i| point[i] - clamp[i]);
    let length = dot(offset, offset).sqrt();
    let normal = offset.map(|value| value / length);
    (
        std::array::from_fn(|axis| clamp[axis] + normal[axis] * bevel),
        normal,
    )
}

fn sphere(builder: &mut Builder, half: [f64; 3]) {
    for lat in 0..=LATITUDES {
        let phi = std::f64::consts::PI * f64::from(lat) / f64::from(LATITUDES);
        for lon in 0..=LONGITUDES {
            let theta = std::f64::consts::TAU * f64::from(lon) / f64::from(LONGITUDES);
            let unit = [phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos()];
            let normal = normalize(std::array::from_fn(|axis| unit[axis] / half[axis]));
            builder.vertex(
                std::array::from_fn(|axis| unit[axis] * half[axis]),
                normal,
                [
                    f64::from(lon) / f64::from(LONGITUDES),
                    f64::from(lat) / f64::from(LATITUDES),
                ],
            );
        }
    }
    connect_grid(builder, LATITUDES, LONGITUDES);
}

fn cylinder(builder: &mut Builder, half: [f64; 3]) {
    let bottom_center = builder.vertex([0.0, 0.0, -half[2]], [0.0, 0.0, -1.0], [0.5, 0.5]);
    let top_center = builder.vertex([0.0, 0.0, half[2]], [0.0, 0.0, 1.0], [0.5, 0.5]);
    let mut previous = None;
    for segment in 0..=LONGITUDES {
        let u = f64::from(segment) / f64::from(LONGITUDES);
        let (sin, cos) = (std::f64::consts::TAU * u).sin_cos();
        let normal = normalize([cos / half[0], sin / half[1], 0.0]);
        let uv = [0.5 + 0.5 * cos, 0.5 + 0.5 * sin];
        let low = [cos * half[0], sin * half[1], -half[2]];
        let high = [low[0], low[1], half[2]];
        let bottom = builder.vertex(low, normal, [u, 0.0]);
        let top = builder.vertex(high, normal, [u, 1.0]);
        let floor = builder.vertex(low, [0.0, 0.0, -1.0], uv);
        let lid = builder.vertex(high, [0.0, 0.0, 1.0], uv);
        if let Some((prev_bottom, prev_top, prev_floor, prev_lid)) = previous {
            builder.triangle(prev_bottom, bottom, top);
            builder.triangle(prev_bottom, top, prev_top);
            builder.triangle(bottom_center, floor, prev_floor);
            builder.triangle(top_center, prev_lid, lid);
        }
        previous = Some((bottom, top, floor, lid));
    }
}

fn connect_grid(builder: &mut Builder, rows: u32, columns: u32) {
    for row in 0..rows {
        for column in 0..columns {
            let a = row * (columns + 1) + column;
            let b = a + 1;
            let d = a + (columns + 1);
            let c = d + 1;
            builder.triangle(a, b, c);
            builder.triangle(a, c, d);
        }
    }
}

fn normalize(value: [f64; 3]) -> [f64; 3] {
    let length = dot(value, value).sqrt();
    value.map(|component| component / length)
}

fn dot(left: [f64; 3], right: [f64; 3]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_primitives_respect_authored_extents() {
        for kind in [Kind::Box, Kind::Sphere, Kind::Cylinder, Kind::BevelBox] {
            let value = mesh(Primitive {
                kind,
                size: [1_200, 800, 600],
            })
            .unwrap();
            let vertices = value.lods()[0].vertices();
            for axis in 0..3 {
                let minimum = vertices
                    .iter()
                    .map(|vertex| vertex.position_millimeters[axis])
                    .min()
                    .unwrap();
                let maximum = vertices
                    .iter()
                    .map(|vertex| vertex.position_millimeters[axis])
                    .max()
                    .unwrap();
                assert!(maximum - minimum <= i64::from([1_200, 800, 600][axis]));
            }
            assert!(!value.lods()[0].indices().is_empty());
        }
    }
}
