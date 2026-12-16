use std::collections::{BTreeSet, HashMap};

use crate::Shape;
use worldrunner::scene::plan::{MeshHandle, SceneMesh, SceneMeshLod, SceneVertex};

const FULL_CIRCLE: f64 = std::f64::consts::TAU;
const SPHERE_LATITUDE_SEGMENTS: usize = 16;
const SPHERE_LONGITUDE_SEGMENTS: usize = 32;
const CYLINDER_SEGMENTS: usize = 32;
const BEVEL_SEGMENTS: usize = 8;
const MICRO: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct PrimitiveKey {
    kind: i32,
    size: [i32; 3],
}

impl PrimitiveKey {
    pub fn for_shape(shape: &Shape) -> Result<Self, String> {
        if !(0..=3).contains(&shape.kind) {
            return Err(format!("unknown primitive kind {}", shape.kind));
        }
        if shape.size.iter().any(|dimension| *dimension <= 0) {
            return Err(format!(
                "primitive dimensions must be positive, got {:?}",
                shape.size
            ));
        }
        Ok(Self {
            kind: shape.kind,
            size: shape.size,
        })
    }
}

pub(super) struct MeshCatalog {
    pub meshes: Vec<SceneMesh>,
    pub handles: HashMap<PrimitiveKey, MeshHandle>,
}

pub(super) fn build(shapes: &[Shape]) -> Result<MeshCatalog, String> {
    let keys = shapes
        .iter()
        .map(PrimitiveKey::for_shape)
        .collect::<Result<BTreeSet<_>, _>>()?;
    let mut meshes = Vec::with_capacity(keys.len());
    let mut handles = HashMap::with_capacity(keys.len());
    for key in keys {
        let raw = u32::try_from(meshes.len()).map_err(|_| "too many scene meshes")?;
        meshes.push(mesh(key)?);
        handles.insert(key, MeshHandle::from_raw(raw));
    }
    Ok(MeshCatalog { meshes, handles })
}

fn mesh(key: PrimitiveKey) -> Result<SceneMesh, String> {
    let mut builder = MeshBuilder::default();
    let half = key.size.map(|dimension| f64::from(dimension) * 0.5);
    match key.kind {
        0 => rounded_box(&mut builder, half, 0.0),
        1 => sphere(&mut builder, half),
        2 => cylinder(&mut builder, half),
        3 => rounded_box(
            &mut builder,
            half,
            half.into_iter().fold(f64::INFINITY, f64::min) * 0.12,
        ),
        _ => unreachable!("primitive kind is validated before mesh construction"),
    }
    let lod = SceneMeshLod::new(0, builder.vertices, builder.indices, None)
        .map_err(|error| error.to_string())?;
    SceneMesh::new(vec![lod]).map_err(|error| error.to_string())
}

#[derive(Default)]
struct MeshBuilder {
    vertices: Vec<SceneVertex>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    fn vertex(&mut self, position: [f64; 3], normal: [f64; 3], uv: [f64; 2]) -> u32 {
        let index = self.vertices.len() as u32;
        self.vertices.push(SceneVertex {
            tangent_micro: None,
            position_millimeters: position.map(|value| value.round() as i64),
            normal_micro: normal.map(|value| (value * MICRO).round() as i64),
            texcoord_micro: uv.map(|value| (value * MICRO).round() as i64),
        });
        index
    }

    fn triangle(&mut self, a: u32, b: u32, c: u32) {
        let pa = position(self.vertices[a as usize]);
        let pb = position(self.vertices[b as usize]);
        let pc = position(self.vertices[c as usize]);
        let na = normal(self.vertices[a as usize]);
        let nb = normal(self.vertices[b as usize]);
        let nc = normal(self.vertices[c as usize]);
        let cross = subtract(pb, pa).cross(subtract(pc, pa));
        if cross.length() <= f64::EPSILON {
            return;
        }
        if cross.dot(na.add(nb).add(nc)) < 0.0 {
            self.indices.extend_from_slice(&[a, c, b]);
        } else {
            self.indices.extend_from_slice(&[a, b, c]);
        }
    }
}

#[derive(Clone, Copy)]
struct Vec3([f64; 3]);
impl Vec3 {
    fn cross(self, rhs: Self) -> Self {
        Self([
            self.0[1] * rhs.0[2] - self.0[2] * rhs.0[1],
            self.0[2] * rhs.0[0] - self.0[0] * rhs.0[2],
            self.0[0] * rhs.0[1] - self.0[1] * rhs.0[0],
        ])
    }
    fn dot(self, rhs: Self) -> f64 {
        self.0.iter().zip(rhs.0).map(|(a, b)| a * b).sum()
    }
    fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
    fn normalized(self) -> Self {
        let length = self.length();
        Self(self.0.map(|value| value / length))
    }
    fn add(self, rhs: Self) -> Self {
        Self(std::array::from_fn(|index| self.0[index] + rhs.0[index]))
    }
}

fn position(vertex: SceneVertex) -> Vec3 {
    Vec3(vertex.position_millimeters.map(|value| value as f64))
}
fn normal(vertex: SceneVertex) -> Vec3 {
    Vec3(vertex.normal_micro.map(|value| value as f64 / MICRO))
}
fn subtract(left: Vec3, right: Vec3) -> Vec3 {
    Vec3(std::array::from_fn(|index| left.0[index] - right.0[index]))
}

fn rounded_box(builder: &mut MeshBuilder, half: [f64; 3], bevel: f64) {
    for axis in 0..3 {
        let u_axis = (axis + 1) % 3;
        let v_axis = (axis + 2) % 3;
        for sign in [-1.0, 1.0] {
            let first = builder.vertices.len() as u32;
            for row in 0..=BEVEL_SEGMENTS {
                for column in 0..=BEVEL_SEGMENTS {
                    let mut point = [0.0; 3];
                    point[axis] = sign * 0.5;
                    point[u_axis] = column as f64 / BEVEL_SEGMENTS as f64 - 0.5;
                    point[v_axis] = row as f64 / BEVEL_SEGMENTS as f64 - 0.5;
                    let (position, normal) = rounded_point(point, half, bevel, axis, sign);
                    builder.vertex(position, normal, [point[u_axis] + 0.5, point[v_axis] + 0.5]);
                }
            }
            for row in 0..BEVEL_SEGMENTS {
                for column in 0..BEVEL_SEGMENTS {
                    let a = first + (row * (BEVEL_SEGMENTS + 1) + column) as u32;
                    let b = a + 1;
                    let d = a + (BEVEL_SEGMENTS + 1) as u32;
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
        let mut normal = [0.0; 3];
        normal[face_axis] = face_sign;
        return (
            std::array::from_fn(|index| point[index] * half[index] * 2.0),
            normal,
        );
    }
    let core = half.map(|extent| extent - bevel);
    let scaled: [f64; 3] = std::array::from_fn(|index| point[index] * half[index] * 2.0);
    let clamped: [f64; 3] =
        std::array::from_fn(|index| scaled[index].clamp(-core[index], core[index]));
    let offset = Vec3(std::array::from_fn(|index| scaled[index] - clamped[index]));
    let direction = offset.normalized();
    let position = std::array::from_fn(|index| clamped[index] + direction.0[index] * bevel);
    (position, direction.0)
}

fn sphere(builder: &mut MeshBuilder, half: [f64; 3]) {
    for latitude in 0..=SPHERE_LATITUDE_SEGMENTS {
        let phi = std::f64::consts::PI * latitude as f64 / SPHERE_LATITUDE_SEGMENTS as f64;
        for longitude in 0..=SPHERE_LONGITUDE_SEGMENTS {
            let theta = FULL_CIRCLE * longitude as f64 / SPHERE_LONGITUDE_SEGMENTS as f64;
            let unit = [phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos()];
            let point = std::array::from_fn(|axis| unit[axis] * half[axis]);
            let ellipsoid_normal =
                Vec3(std::array::from_fn(|axis| unit[axis] / half[axis])).normalized();
            builder.vertex(
                point,
                ellipsoid_normal.0,
                [
                    longitude as f64 / SPHERE_LONGITUDE_SEGMENTS as f64,
                    latitude as f64 / SPHERE_LATITUDE_SEGMENTS as f64,
                ],
            );
        }
    }
    connect_grid(builder, SPHERE_LATITUDE_SEGMENTS, SPHERE_LONGITUDE_SEGMENTS);
}

fn cylinder(builder: &mut MeshBuilder, half: [f64; 3]) {
    let bottom_center = builder.vertex([0.0, 0.0, -half[2]], [0.0, 0.0, -1.0], [0.5, 0.5]);
    let top_center = builder.vertex([0.0, 0.0, half[2]], [0.0, 0.0, 1.0], [0.5, 0.5]);
    let bottom = (0..CYLINDER_SEGMENTS)
        .map(|segment| cylinder_vertex(builder, segment, half, -1.0, false))
        .collect::<Vec<_>>();
    let top = (0..CYLINDER_SEGMENTS)
        .map(|segment| cylinder_vertex(builder, segment, half, 1.0, false))
        .collect::<Vec<_>>();
    let bottom_cap = (0..CYLINDER_SEGMENTS)
        .map(|segment| cylinder_vertex(builder, segment, half, -1.0, true))
        .collect::<Vec<_>>();
    let top_cap = (0..CYLINDER_SEGMENTS)
        .map(|segment| cylinder_vertex(builder, segment, half, 1.0, true))
        .collect::<Vec<_>>();
    for segment in 0..CYLINDER_SEGMENTS {
        let next = (segment + 1) % CYLINDER_SEGMENTS;
        builder.triangle(bottom[segment], bottom[next], top[next]);
        builder.triangle(bottom[segment], top[next], top[segment]);
        builder.triangle(bottom_center, bottom_cap[next], bottom_cap[segment]);
        builder.triangle(top_center, top_cap[segment], top_cap[next]);
    }
}

fn cylinder_vertex(
    builder: &mut MeshBuilder,
    segment: usize,
    half: [f64; 3],
    cap_sign: f64,
    cap: bool,
) -> u32 {
    let angle = FULL_CIRCLE * segment as f64 / CYLINDER_SEGMENTS as f64;
    let radial = [angle.cos(), angle.sin()];
    let normal = if cap {
        [0.0, 0.0, cap_sign]
    } else {
        [radial[0] / half[0], radial[1] / half[1], 0.0]
    };
    let position = [radial[0] * half[0], radial[1] * half[1], cap_sign * half[2]];
    let uv = if cap {
        [radial[0] * 0.5 + 0.5, radial[1] * 0.5 + 0.5]
    } else {
        [
            segment as f64 / CYLINDER_SEGMENTS as f64,
            (cap_sign + 1.0) * 0.5,
        ]
    };
    builder.vertex(position, Vec3(normal).normalized().0, uv)
}

fn connect_grid(builder: &mut MeshBuilder, rows: usize, columns: usize) {
    for row in 0..rows {
        for column in 0..columns {
            let a = (row * (columns + 1) + column) as u32;
            let b = a + 1;
            let d = a + (columns + 1) as u32;
            let c = d + 1;
            builder.triangle(a, b, c);
            builder.triangle(a, c, d);
        }
    }
}
