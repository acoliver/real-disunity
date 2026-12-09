//! Curved foliage culling bounds against the shader's own bend, sampled on the CPU.
//!
//! `shader_port` is `foliage.wgsl` line for line (checked against the GPU by
//! `shader::foliage_bend_port_tests`). Every case bends the vertices of a mesh box at every
//! sampled wind state, including both ends of each band, and every bent vertex must lie in the
//! box `wind_bounds` gives the placement.

use glam::{Quat, Vec3};
use worldrunner_render_plan::*;

use super::MeshSelection;
use crate::foliage_bend::FoliageBend;
use crate::foliage_bend::shader_port::{self, Inputs, State};
use crate::geometry::model_matrix;

#[derive(Clone, Copy)]
struct Spec {
    direction: [i32; 3],
    amplitude: u32,
    extents: [u32; 2],
    curve: u32,
    perturb: [u32; 2],
    strength: u32,
    minimum_arc: bool,
    origin: [i32; 3],
    field: bool,
}

/// Stranded's Hazelnut canopy at the idle wind (`games/stranded` variant tests).
const HAZELNUT: Spec = Spec {
    direction: [1_000_000, 0, 0],
    amplitude: 295,
    extents: [5770, 3774],
    curve: 1_000_000,
    perturb: [100_000, 100_000],
    strength: 3_434_286,
    minimum_arc: true,
    origin: [0; 3],
    field: false,
};

impl Spec {
    fn wind(self) -> SceneWind {
        let bands = self
            .perturb
            .map(|perturb| SceneWindBand::new(1_750_000, perturb, 150_000).unwrap());
        let foliage = SceneFoliageWind::new(
            SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            self.extents,
            self.curve,
            bands,
            SceneWindPhase::WorldPosition,
        )
        .unwrap()
        .with_strength(self.strength)
        .unwrap()
        .with_origin(self.origin)
        .with_arc(if self.minimum_arc {
            SceneWindArc::MinimumHalfDegree
        } else {
            SceneWindArc::StraightLimit
        });
        let wind = SceneWind::new(
            SceneDirection::new(self.direction).unwrap(),
            self.amplitude,
            1000,
            0,
        )
        .unwrap()
        .with_foliage(foliage);
        if self.field {
            let field =
                ScenePlanarWindField::new(TextureHandle::from_raw(0), [0; 2], [1000; 2], [None; 2])
                    .unwrap();
            return wind.with_field(field);
        }
        wind
    }

    /// The shader inputs, converted here from the descriptor rather than by `FoliageBend`.
    #[expect(clippy::cast_precision_loss, reason = "test inputs are small integers")]
    fn inputs(self, shape: Option<SceneFoliageWindShape>) -> Inputs {
        let [axial, radial] =
            shape.map_or(self.extents, SceneFoliageWindShape::extents_millimeters);
        let strength = shape.map_or(self.strength, SceneFoliageWindShape::strength_micro);
        Inputs {
            origin: Vec3::from_array(self.origin.map(|v| v as f32 / 1000.0)),
            axis: Vec3::Z,
            curve: self.curve as f32 / 1e6,
            settings: [
                axial as f32 / 1000.0,
                radial as f32 / 1000.0,
                strength as f32 / 1e6,
            ],
            minimum_arc: self.minimum_arc,
        }
    }

    /// The wind states: both bands swept over `1 +- perturb` including both ends, or with a
    /// field, texels and modifiers of every size including none.
    #[expect(clippy::cast_precision_loss, reason = "test inputs are small integers")]
    fn states(self) -> Vec<State> {
        let amplitude = self.amplitude as f32 / 1000.0;
        let sweep = |perturb: u32| {
            let perturb = perturb as f32 / 1e6;
            (0..5).map(move |i| 1.0 - perturb + perturb * 0.5 * i as f32)
        };
        let mut states = Vec::new();
        for primary in sweep(self.perturb[0]) {
            for radial in sweep(self.perturb[1]) {
                let bands = [primary, radial];
                if self.field {
                    for texel in [-60.0, -1.0, 0.0, 0.4, 3.0, 60.0] {
                        for [x, y] in [[1.0, 0.0], [0.6, -0.8], [0.0, 1.0]] {
                            for modifiers in [Vec3::ZERO, Vec3::new(0.5, -2.0, 0.0)] {
                                states.push(State {
                                    bands,
                                    base_force: Vec3::new(x, y, 0.0) * texel * amplitude,
                                    modifiers: Some(modifiers),
                                });
                            }
                        }
                    }
                } else {
                    let direction = Vec3::from_array(self.direction.map(|v| v as f32)).normalize();
                    states.push(State {
                        bands,
                        base_force: direction * amplitude,
                        modifiers: None,
                    });
                }
            }
        }
        states
    }
}

struct Case {
    name: &'static str,
    spec: Spec,
    /// Mesh-local box corners in millimetres.
    mesh: [[i64; 3]; 2],
    transform: SceneTransform,
    shape: Option<SceneFoliageWindShape>,
    /// Whether the box is tight enough that shrinking it by 5% must expose a bent vertex. The
    /// others are dominated by the f32 trigonometry allowance or by an unbounded field force.
    tight: bool,
}

fn mesh([low, high]: [[i64; 3]; 2]) -> MeshSelection {
    let vertex = |position: [i64; 3]| SceneVertex {
        tangent_micro: None,
        position_millimeters: position,
        normal_micro: [0, 0, 1_000_000],
        texcoord_micro: [0; 2],
    };
    let lod = SceneMeshLod::new(0, vec![vertex(low), vertex(high)], vec![0, 1, 0], None).unwrap();
    MeshSelection::new(&SceneMesh::new(vec![lod]).unwrap())
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "test bases are small and rounded"
)]
fn placed(position: [i64; 3], linear: glam::Mat3) -> SceneTransform {
    let column = |c: Vec3| c.to_array().map(|v| (f64::from(v) * 1e6).round() as i64);
    SceneTransform::from_basis(
        position,
        [
            column(linear.x_axis),
            column(linear.y_axis),
            column(linear.z_axis),
        ],
    )
}

fn yawed(position: [i64; 3], degrees: f32, scale: f32) -> SceneTransform {
    placed(
        position,
        glam::Mat3::from_quat(Quat::from_rotation_z(degrees.to_radians())) * scale,
    )
}

fn cases() -> Vec<Case> {
    let mut cases = hazelnut_cases();
    cases.extend(other_cases());
    cases
}

/// Stranded's Hazelnut idle wind under several placements.
fn hazelnut_cases() -> Vec<Case> {
    let hazelnut_box = [[-3000, -3000, 0], [3000, 3000, 6000]];
    let tilted = glam::Mat3::from_quat(
        Quat::from_rotation_z(70_f32.to_radians()) * Quat::from_rotation_x(10_f32.to_radians()),
    );
    let mirrored = glam::Mat3::from_cols(
        Vec3::new(1.2, 0.0, 0.0),
        Vec3::new(0.0, -0.8, 0.1),
        Vec3::new(0.1, 0.0, 1.0),
    );
    vec![
        Case {
            name: "hazelnut idle",
            spec: HAZELNUT,
            mesh: hazelnut_box,
            transform: yawed([100_000, 200_000, 5_000], 0.0, 1.0),
            shape: None,
            tight: true,
        },
        Case {
            name: "hazelnut yawed and scaled",
            spec: HAZELNUT,
            mesh: hazelnut_box,
            transform: yawed([-2_500_000, 1_800_000, 40_000], 30.0, 1.3),
            shape: None,
            tight: true,
        },
        Case {
            name: "hazelnut tilted",
            spec: HAZELNUT,
            mesh: hazelnut_box,
            transform: placed([0; 3], tilted),
            shape: None,
            tight: true,
        },
        Case {
            name: "hazelnut placed shape",
            spec: HAZELNUT,
            mesh: hazelnut_box,
            transform: yawed([0; 3], 200.0, 1.0),
            shape: Some(SceneFoliageWindShape::new([4000, 2000], 6_000_000).unwrap()),
            tight: true,
        },
        Case {
            name: "hazelnut mirrored and sheared",
            spec: HAZELNUT,
            mesh: hazelnut_box,
            transform: placed([7_000, -3_000, 0], mirrored),
            shape: None,
            tight: true,
        },
    ]
}

/// Other trees, curves, hinges and forces, then the cases dominated by allowances.
fn other_cases() -> Vec<Case> {
    vec![
        Case {
            name: "tall tree, strength 8.51",
            spec: Spec {
                direction: [600_000, 800_000, 0],
                extents: [18_000, 5_000],
                strength: 8_510_000,
                ..HAZELNUT
            },
            mesh: [[-5000, -5000, -500], [5000, 5000, 18_000]],
            transform: yawed([0; 3], 45.0, 1.0),
            shape: None,
            tight: true,
        },
        Case {
            name: "curve 3, offset hinge, straight limit",
            spec: Spec {
                direction: [1_000_000, 0, 0],
                amplitude: 500,
                extents: [2000, 1000],
                curve: 3_000_000,
                perturb: [200_000, 300_000],
                strength: 1_000_000,
                minimum_arc: false,
                origin: [200, 100, 300],
                field: false,
            },
            mesh: [[-1000, -1000, -500], [1000, 1000, 3000]],
            transform: yawed([0; 3], 15.0, 0.8),
            shape: None,
            tight: true,
        },
        Case {
            name: "saturated arcs",
            spec: Spec {
                direction: [0, 1_000_000, 0],
                amplitude: 2000,
                extents: [3000, 1000],
                perturb: [500_000, 500_000],
                strength: 16_000_000,
                ..HAZELNUT
            },
            mesh: [[-2000, -2000, 0], [2000, 2000, 6000]],
            transform: yawed([0; 3], 0.0, 1.0),
            shape: None,
            tight: true,
        },
        Case {
            name: "minimum arc at zero amplitude",
            spec: Spec {
                amplitude: 0,
                extents: [4000, 2000],
                ..HAZELNUT
            },
            mesh: [[-2000, -2000, 0], [2000, 2000, 8000]],
            transform: yawed([0; 3], 0.0, 1.0),
            shape: None,
            tight: false,
        },
        Case {
            name: "wind field",
            spec: Spec {
                extents: [4000, 2000],
                field: true,
                ..HAZELNUT
            },
            mesh: [[-2000, -2000, 0], [2000, 2000, 5000]],
            transform: yawed([0; 3], 0.0, 1.0),
            shape: None,
            tight: false,
        },
    ]
}

/// The bent world positions of a 7x7x7 grid of the mesh box at every wind state.
#[expect(clippy::cast_precision_loss, reason = "grid indices are tiny")]
fn bent(case: &Case) -> Vec<Vec3> {
    let model = model_matrix(&case.transform);
    let [low, high] = case
        .mesh
        .map(|corner| Vec3::from_array(corner.map(|v| v as f32 / 1000.0)));
    let inputs = case.spec.inputs(case.shape);
    let states = case.spec.states();
    let mut points = Vec::new();
    for [i, j, k] in (0..7).flat_map(|i| (0..7).flat_map(move |j| (0..7).map(move |k| [i, j, k]))) {
        let local = low + (high - low) * Vec3::new(i as f32, j as f32, k as f32) / 6.0;
        let world = model.transform_point3(local);
        for state in &states {
            points.push(world + shader_port::displacement(world, model, inputs, *state));
        }
    }
    points
}

fn bounds(case: &Case) -> super::Bounds {
    let bend = FoliageBend::of(case.spec.wind())
        .unwrap()
        .with_shape(case.shape);
    mesh(case.mesh).wind_bounds(&case.transform, Vec3::ZERO, Some(bend), [0.0; 2], 0.0)
}

#[test]
fn every_bent_vertex_lies_in_its_curved_wind_bounds() {
    for case in cases() {
        let bounds = bounds(&case);
        let points = bent(&case);
        for point in &points {
            assert!(
                point.cmpge(bounds.min).all() && point.cmple(bounds.max).all(),
                "{}: {point} outside {:?}",
                case.name,
                bounds
            );
        }
        let reached = points
            .iter()
            .fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[lo, hi], p| {
                [lo.min(*p), hi.max(*p)]
            });
        eprintln!(
            "{}: bound {:?}..{:?}, bent vertices {:?}..{:?}",
            case.name, bounds.min, bounds.max, reached[0], reached[1]
        );
        if case.tight {
            // A box 5% smaller about its centre must lose a bent vertex, so the sampling
            // reaches the bound and this test would catch a bound that is too small.
            let center = (bounds.min + bounds.max) * 0.5;
            let half = (bounds.max - bounds.min) * 0.5 * 0.95;
            assert!(
                points
                    .iter()
                    .any(|p| p.cmplt(center - half).any() || p.cmpgt(center + half).any()),
                "{}: the 5% smaller box still holds every bent vertex",
                case.name
            );
        }
    }
}

#[test]
fn curved_bounds_are_smaller_than_six_radii_for_stranded_idle_wind() {
    for case in cases()
        .into_iter()
        .filter(|case| case.spec.amplitude == HAZELNUT.amplitude && !case.spec.field)
    {
        let selection = mesh(case.mesh);
        let model = model_matrix(&case.transform);
        let scale = crate::geometry::linear_stretch(model);
        let origin = Vec3::from_array(
            case.spec
                .origin
                .map(|v| f32::from(i16::try_from(v).unwrap()) / 1000.0),
        );
        // The growth every curved material had before the bound followed the bend.
        let old = selection
            .world_bounds(&case.transform)
            .expanded(Vec3::splat(
                (6.0 * selection.radius() + 7.0 * origin.length()) * scale,
            ));
        let new = bounds(&case);
        assert!(
            new.min.cmpgt(old.min).all() && new.max.cmplt(old.max).all(),
            "{}: {new:?} not inside {old:?}",
            case.name
        );
        let volume = |b: super::Bounds| (b.max - b.min).element_product();
        eprintln!(
            "{}: old box {:?}, new box {:?}, volume ratio {:.4}",
            case.name,
            old.max - old.min,
            new.max - new.min,
            volume(new) / volume(old)
        );
    }
}

#[test]
fn placed_foliage_shape_reaches_the_culling_box() {
    // A placement's own extents and strength replace the material's, as in the shader: the
    // stronger placed shape bends farther than the material alone would.
    let case = &cases()[3];
    let material_only = mesh(case.mesh).wind_bounds(
        &case.transform,
        Vec3::ZERO,
        FoliageBend::of(case.spec.wind()),
        [0.0; 2],
        0.0,
    );
    let placed = bounds(case);
    assert_ne!(material_only.max, placed.max);
}
