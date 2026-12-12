//! Where the curved foliage bend of `shader/foliage.wgsl` can carry a placement's vertices, for
//! culling.
//!
//! The shader splits a vertex at `p` from the hinge into a height `h` along the foliage axis and an
//! attachment `a = p - axis * h` (the height is clamped to the axial extent). It moves the height
//! point along an arc toward the force, turns the attachment about the hinge line `force x axis`
//! by that arc's angle and blends in a second arc of the turned attachment, so the bent vertex is
//!
//! `q = force_unit * (lateral_b + blend * lateral_r) + sign(h) * axis * axial_b
//!      + turned_unit * ((1 - blend) * |a| + blend * axial_r)`
//!
//! with each arc's lateral and axial lengths fixed by its length and curvature. For every world
//! axis direction `e` the bound adds the largest `e` component of the height arc over the heights
//! and curvatures the placement can have to the largest `e` component of the attachment terms over
//! the attachment lengths, radial curvatures and turns. Intervals of height, attachment length and
//! curvature are bounded with the monotonicity of each length, so no sample can miss a maximum.
//! Without a wind field every force points along the material's wind direction; with one the
//! force can point anywhere and has no bound the CPU can read, so the arcs reach their limit.

use std::f64::consts::{FRAC_PI_2, PI};

use glam::{DQuat, DVec3, Mat3, Mat4, Vec3};
use worldrunner_render_plan::{SceneFoliageWindShape, SceneWind, SceneWindArc};

/// WGSL's absolute error bound for f32 `sin` and `cos` on `[-pi, pi]`.
const TRIG_ERROR: f64 = 1.0 / 2048.0;
/// Below this angle the shader's arcs use a Taylor series rather than `sin` and `cos`.
const TAYLOR_ANGLE: f64 = 0.01;
/// Room for the relative error of the shader's `atan` and `pow` in its curvatures.
const CURVATURE_SLACK: f64 = 1.001;
/// The force at or below which the shader does not turn the attachment.
const TURNING_FORCE: f64 = 0.001;
/// Steps over each sign of the height, over the attachment length and over each curvature range.
const HEIGHT_STEPS: u32 = 8;
const ATTACHMENT_STEPS: u32 = 12;
const CURVATURE_STEPS: u32 = 4;
/// Below this sine between force and axis the f32 hinge line has no reliable direction.
const PARALLEL_SINE: f64 = 1e-3;

/// What the curved bend of one material reads, converted as the material uniform converts it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FoliageBend {
    /// The hinge in mesh-local metres.
    origin: Vec3,
    /// The unit bend axis in mesh-local space.
    axis: Vec3,
    /// Axial and radial extents in metres.
    extents: [f32; 2],
    strength: f32,
    curve: f32,
    /// Primary and radial band perturbations; each band's gain lies in `1 +- perturb`.
    perturb: [f32; 2],
    /// The unit force direction and its base magnitude in metres, or `None` when a wind field
    /// supplies the force. Any texture format can carry the field, so the CPU cannot bound it.
    force: Option<(Vec3, f32)>,
    minimum_arc: bool,
}

/// A parallelepiped in world metres: its centre and three half axes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Solid {
    pub center: Vec3,
    pub half_axes: [Vec3; 3],
}

impl Solid {
    /// An axis-aligned cube.
    pub(crate) fn cube(center: Vec3, half: f32) -> Self {
        Self {
            center,
            half_axes: [Vec3::X * half, Vec3::Y * half, Vec3::Z * half],
        }
    }

    /// A mesh-local box under `model`.
    pub(crate) fn of_box(min: Vec3, max: Vec3, model: Mat4) -> Self {
        let half = (max - min) * 0.5;
        Self {
            center: model.transform_point3((min + max) * 0.5),
            half_axes: [
                model.x_axis.truncate() * half.x,
                model.y_axis.truncate() * half.y,
                model.z_axis.truncate() * half.z,
            ],
        }
    }
}

impl FoliageBend {
    /// The curved bend of `wind`, if it has one.
    #[expect(
        clippy::cast_precision_loss,
        reason = "the same quantized-to-f32 conversion as the material uniform"
    )]
    pub(crate) fn of(wind: SceneWind) -> Option<Self> {
        let foliage = wind.foliage()?;
        let [axial, radial] = foliage.extents_millimeters();
        let [axial, radial, strength] =
            crate::geometry::foliage_parameters(axial, radial, foliage.strength_micro());
        let micro = |value: u32| value as f32 / 1_000_000.0;
        Some(Self {
            origin: Vec3::from_array(foliage.origin_millimeters().map(|v| v as f32 / 1000.0)),
            axis: Vec3::from_array(foliage.axis().components_micro().map(|v| v as f32)).normalize(),
            extents: [axial, radial],
            strength,
            curve: micro(foliage.curve_micro()),
            perturb: foliage.bands().map(|band| micro(band.perturb_micro())),
            force: wind.field().is_none().then(|| {
                (
                    crate::pipeline::features::direction(wind),
                    wind.amplitude_millimeters() as f32 / 1000.0,
                )
            }),
            minimum_arc: foliage.arc() == SceneWindArc::MinimumHalfDegree,
        })
    }

    /// The bend of one placement: its object's foliage shape replaces the material's extents
    /// and strength, as the instance attribute does in the shader.
    #[must_use]
    pub(crate) fn with_shape(mut self, shape: Option<SceneFoliageWindShape>) -> Self {
        if let Some(shape) = shape {
            let [axial, radial] = shape.extents_millimeters();
            let [axial, radial, strength] =
                crate::geometry::foliage_parameters(axial, radial, shape.strength_micro());
            self.extents = [axial, radial];
            self.strength = strength;
        }
        self
    }

    /// The world box, as minimum and maximum corners, that holds every vertex the bend can draw
    /// at any clock for a placement with `model` whose undeformed world vertices lie in the union
    /// of `solids` grown by `pad` metres. It includes the shader's f32 trigonometry error; the
    /// corners narrow to f32 here, so callers round them outward.
    pub(crate) fn bounds(self, model: Mat4, solids: &[Solid], pad: f32) -> [Vec3; 2] {
        let linear = Mat3::from_mat4(model).as_dmat3();
        let hinge = model.transform_point3(self.origin).as_dvec3();
        let axis = (linear * self.axis.as_dvec3()).normalize();
        let rest = Rest::new(
            solids,
            hinge,
            f64::from(pad),
            axis,
            f64::from(self.extents[0]),
        );
        let reach = Reach::new(self, &rest, axis);
        let corner = |sign: f64| {
            DVec3::new(
                reach.along(sign * DVec3::X),
                reach.along(sign * DVec3::Y),
                reach.along(sign * DVec3::Z),
            )
        };
        [
            (hinge - corner(-1.0)).as_vec3(),
            (hinge + corner(1.0)).as_vec3(),
        ]
    }

    /// The smallest and largest curvature of the height arc and of the attachment arc, at the
    /// smallest and largest force the bands and strength allow.
    fn curvatures(self) -> [[f64; 2]; 2] {
        let [axial, radial] = self.extents.map(f64::from);
        let [primary, detail] = self.perturb.map(f64::from);
        let strength = f64::from(self.strength);
        let base = self
            .force
            .map(|(_, amplitude)| f64::from(amplitude) * strength);
        let main = [
            base.map_or(0.0, |base| base * (1.0 - primary)),
            base.map_or(f64::INFINITY, |base| base * (1.0 + primary)),
        ];
        let radial_force = [
            main[0] * (1.0 - detail) * strength,
            base.map_or(f64::INFINITY, |_| main[1] * (1.0 + detail) * strength),
        ];
        let curvature = |force: f64, extent: f64| {
            let angle = 2.0 * (force / extent).atan();
            let angle = if self.minimum_arc {
                angle.max(PI / 360.0)
            } else {
                angle
            };
            angle / extent
        };
        let main = main.map(|force| curvature(force, axial).min(2.0));
        let radial = radial_force.map(|force| curvature(force, radial));
        [
            [main[0] / CURVATURE_SLACK, main[1] * CURVATURE_SLACK],
            [radial[0] / CURVATURE_SLACK, radial[1] * CURVATURE_SLACK],
        ]
    }

    /// The shader's stiffening weight at a height, floored as the shader floors it.
    fn weight(self, height: f64) -> f64 {
        (height / f64::from(self.extents[0]))
            .min(1.0)
            .powf(f64::from(self.curve) - 1.0)
            .max(1e-7)
    }
}

/// The undeformed vertices relative to the hinge: a union of parallelepipeds grown by a pad.
struct Rest {
    solids: Vec<(DVec3, [DVec3; 3])>,
    pad: f64,
    axis: DVec3,
    axial: f64,
}

impl Rest {
    fn new(solids: &[Solid], hinge: DVec3, pad: f64, axis: DVec3, axial: f64) -> Self {
        Self {
            solids: solids
                .iter()
                .map(|solid| {
                    (
                        solid.center.as_dvec3() - hinge,
                        solid.half_axes.map(Vec3::as_dvec3),
                    )
                })
                .collect(),
            pad,
            axis,
            axial,
        }
    }

    /// The largest `v . p` over the vertices.
    fn support(&self, v: DVec3) -> f64 {
        self.solids
            .iter()
            .map(|(center, axes)| {
                v.dot(*center) + axes.iter().map(|a| v.dot(*a).abs()).sum::<f64>()
            })
            .fold(f64::NEG_INFINITY, f64::max)
            + self.pad * v.length()
    }

    /// The largest `v . a` over the attachments `a = p - axis * min(p . axis, axial)`.
    fn attachment_support(&self, v: DVec3) -> f64 {
        let along = v.dot(self.axis);
        let across = self.support(v - self.axis * along);
        if along < 0.0 {
            return across;
        }
        across.max(self.support(v) - along * self.axial)
    }

    /// The smallest and largest height `min(p . axis, axial)`.
    fn heights(&self) -> [f64; 2] {
        [
            (-self.support(-self.axis)).min(self.axial),
            self.support(self.axis).min(self.axial),
        ]
    }

    /// The longest attachment. Its length is convex in `p` and moves by at most the distance `p`
    /// moves, so the corners and the pad bound it.
    fn longest_attachment(&self) -> f64 {
        let mut longest = 0.0_f64;
        for (center, axes) in &self.solids {
            for corner in 0..8 {
                let mut p = *center;
                for (bit, axis) in axes.iter().enumerate() {
                    p += if corner & (1 << bit) == 0 {
                        -*axis
                    } else {
                        *axis
                    };
                }
                let height = p.dot(self.axis).min(self.axial);
                longest = longest.max((p - self.axis * height).length());
            }
        }
        longest + self.pad
    }
}

/// One step of the height arc: its sign, the range of its lateral and axial lengths and the
/// trigonometry error.
struct HeightStep {
    sign: f64,
    lateral: [f64; 2],
    axial: [f64; 2],
    error: f64,
}

/// One step of the attachment arc: the range of `axial / length`, the range of its lateral
/// length, the longest attachment and the trigonometry error.
struct AttachmentStep {
    ratio: [f64; 2],
    lateral: [f64; 2],
    length: f64,
    error: f64,
}

/// The per-direction reach of one placement's bend around its hinge.
struct Reach<'a> {
    rest: &'a Rest,
    axis: DVec3,
    direction: Option<DVec3>,
    heights: Vec<HeightStep>,
    attachments: Vec<AttachmentStep>,
    longest: f64,
    turn: f64,
    hinge_line: Option<DVec3>,
    margin: f64,
}

impl<'a> Reach<'a> {
    fn new(bend: FoliageBend, rest: &'a Rest, axis: DVec3) -> Self {
        let [main, radial] = bend.curvatures();
        let [lowest, highest] = rest.heights();
        let longest = rest.longest_attachment();
        let tallest = lowest.abs().max(highest.abs());
        let direction = bend.force.map(|(direction, _)| direction.as_dvec3());
        let turns = bend.force.is_none_or(|(_, amplitude)| {
            f64::from(amplitude) * (1.0 + f64::from(bend.perturb[0])) * f64::from(bend.strength)
                > TURNING_FORCE
        });
        let turn = if turns {
            (tallest * main[1] * bend.weight(tallest)).min(FRAC_PI_2)
        } else {
            0.0
        };
        let hinge_line = direction
            .filter(|_| turns)
            .map(|direction| direction.cross(axis))
            .filter(|line| line.length() > PARALLEL_SINE)
            .map(DVec3::normalize);
        let rotation_error = if turns {
            3.0 * TRIG_ERROR * longest
        } else {
            0.0
        };
        Self {
            rest,
            axis,
            direction,
            heights: height_steps(bend, [lowest, highest], main),
            attachments: attachment_steps(longest, radial),
            longest,
            turn,
            hinge_line,
            // Lengths, normalizations and sums in f32 round by a few units in the last place.
            margin: rotation_error + 1e-5 * (tallest + longest),
        }
    }

    /// The largest `e . q` over every bent vertex, for a unit world direction `e`.
    fn along(&self, e: DVec3) -> f64 {
        // Without a known direction the force can point along `e`.
        let toward = self.direction.map_or(1.0, |direction| e.dot(direction));
        let up = e.dot(self.axis);
        let pick = |range: [f64; 2], scale: f64| {
            if scale >= 0.0 {
                scale * range[1]
            } else {
                scale * range[0]
            }
        };
        let bent = self
            .heights
            .iter()
            .map(|step| pick(step.lateral, toward) + pick(step.axial, step.sign * up) + step.error)
            .fold(f64::NEG_INFINITY, f64::max);
        let turned = self.turned_support(e);
        let attached = self
            .attachments
            .iter()
            .map(|step| {
                let reach = step.length.min(turned);
                let ratio = if reach >= 0.0 {
                    step.ratio[1]
                } else {
                    step.ratio[0]
                };
                ratio * reach + pick(step.lateral, toward) + step.error
            })
            .fold(self.longest.min(turned), f64::max);
        bent + attached + self.margin
    }

    /// The largest `e . turned(a)` over the attachments and every turn up to the largest. The
    /// turned attachment's `e` component is the attachment's component along `e` turned the
    /// other way, and those directions lie on an arc inside the triangle of its ends and the
    /// meeting point of its end tangents. Support is convex, so the triangle's corners bound it.
    fn turned_support(&self, e: DVec3) -> f64 {
        let Some(line) = self.hinge_line else {
            return self.rest.attachment_support(e) + self.longest * 2.0 * (self.turn / 2.0).sin();
        };
        let end = DQuat::from_axis_angle(line, self.turn) * e;
        let apex = (e + end) / (1.0 + self.turn.cos());
        [e, end, apex]
            .map(|v| self.rest.attachment_support(v))
            .into_iter()
            .fold(f64::NEG_INFINITY, f64::max)
    }
}

fn height_steps(bend: FoliageBend, [lowest, highest]: [f64; 2], main: [f64; 2]) -> Vec<HeightStep> {
    let mut ends = vec![lowest];
    if lowest < 0.0 && highest > 0.0 {
        ends.push(0.0);
    }
    ends.push(highest);
    let mut steps = Vec::new();
    for pair in ends.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        for index in 0..HEIGHT_STEPS {
            let at = |i: u32| from + (to - from) * f64::from(i) / f64::from(HEIGHT_STEPS);
            let [a, b] = [at(index), at(index + 1)];
            let sign = if a + b >= 0.0 { 1.0 } else { -1.0 };
            let [short, long] = [a.abs().min(b.abs()), a.abs().max(b.abs())];
            let [low_weight, high_weight] = [bend.weight(short), bend.weight(long)];
            let error = trig_error(long, main[0] * low_weight, main[1] * high_weight);
            for [low, high] in curvature_steps(main) {
                steps.push(HeightStep {
                    sign,
                    lateral: [
                        lateral(short, low * low_weight),
                        lateral(long, high * high_weight),
                    ],
                    axial: [
                        axial(short, high * high_weight),
                        axial(long, low * low_weight),
                    ],
                    error,
                });
            }
        }
    }
    steps
}

fn attachment_steps(longest: f64, radial: [f64; 2]) -> Vec<AttachmentStep> {
    let mut steps = Vec::new();
    for index in 0..ATTACHMENT_STEPS {
        let at = |i: u32| longest * f64::from(i) / f64::from(ATTACHMENT_STEPS);
        let [short, long] = [at(index), at(index + 1)];
        let error = trig_error(long, radial[0], radial[1]);
        let ratio = |length: f64, curvature: f64| {
            if length > 0.0 {
                axial(length, curvature) / length
            } else {
                1.0
            }
        };
        for [low, high] in curvature_steps(radial) {
            steps.push(AttachmentStep {
                ratio: [ratio(long, high), ratio(short, low)],
                lateral: [lateral(short, low), lateral(long, high)],
                length: long,
                error,
            });
        }
    }
    steps
}

fn curvature_steps([low, high]: [f64; 2]) -> impl Iterator<Item = [f64; 2]> {
    let at = move |i: u32| low + (high - low) * f64::from(i) / f64::from(CURVATURE_STEPS);
    (0..CURVATURE_STEPS).map(move |index| [at(index), at(index + 1)])
}

/// The lateral length of the shader's arc of `length` at `curvature`: it turns until pi/2 and
/// then runs straight. Non-decreasing in both arguments.
fn lateral(length: f64, curvature: f64) -> f64 {
    let turn = length * curvature;
    if turn == 0.0 {
        return 0.0;
    }
    if turn <= FRAC_PI_2 {
        // `1 - cos` as `2 sin^2(t/2)` keeps small turns exact.
        return length * 2.0 * (turn / 2.0).sin().powi(2) / turn;
    }
    length - (FRAC_PI_2 - 1.0) / curvature
}

/// The axial length of the same arc. Non-decreasing in `length`, non-increasing in `curvature`.
fn axial(length: f64, curvature: f64) -> f64 {
    let turn = length * curvature;
    if turn == 0.0 {
        return length;
    }
    if turn <= FRAC_PI_2 {
        return length * turn.sin() / turn;
    }
    1.0 / curvature
}

/// The error the shader's `sin` and `cos` can add to an arc of up to `length` whose curvature
/// lies in `[low, high]`. An arc that uses them has turned at least `TAYLOR_ANGLE`, so its
/// curvature is at least `TAYLOR_ANGLE / length`, and its lateral and axial lengths each divide
/// one error by its curvature.
fn trig_error(length: f64, low: f64, high: f64) -> f64 {
    if length * high < TAYLOR_ANGLE {
        return 0.0;
    }
    2.0 * TRIG_ERROR * (length / TAYLOR_ANGLE).min(1.0 / low)
}

#[cfg(test)]
pub(crate) mod shader_port;

#[cfg(test)]
impl FoliageBend {
    /// A bend about the local Z axis with a fixed force, curve one and no band perturbation.
    pub(crate) fn plain(direction: Vec3, amplitude: f32, extents: [f32; 2], origin: Vec3) -> Self {
        Self {
            origin,
            axis: Vec3::Z,
            extents,
            strength: 1.0,
            curve: 1.0,
            perturb: [0.0; 2],
            force: Some((direction.normalize(), amplitude)),
            minimum_arc: false,
        }
    }
}
