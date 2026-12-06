use glam::{DMat3, DQuat, DVec3, Mat3, Mat4};

use super::{SceneRotation, SceneValidationError};

const MICRO: f64 = 1_000_000.0;
// Six signed triple products fit i128, allowing an exact determinant test.
const MAX_BASIS: i64 = 1 << 40;
const MAX_QUANTIZED_POSITION: f64 = 9.0e15;

/// Affine placement in the scene's native Z-up basis, with exact integer equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneTransform {
    pub position_millimeters: [i64; 3],
    /// Column-major linear map in signed millionths, applied before translation.
    pub basis_millionths: [[i64; 3]; 3],
}

impl SceneTransform {
    pub const IDENTITY: Self = Self::from_uniform_scale([0; 3], 1_000_000);

    /// Constructs a placement. Scene admission calls [`Self::validate`].
    #[must_use]
    pub const fn from_basis(
        position_millimeters: [i64; 3],
        basis_millionths: [[i64; 3]; 3],
    ) -> Self {
        Self {
            position_millimeters,
            basis_millionths,
        }
    }

    #[must_use]
    pub const fn from_uniform_scale(position: [i64; 3], scale: i64) -> Self {
        Self::from_basis(position, [[scale, 0, 0], [0, scale, 0], [0, 0, scale]])
    }

    /// Quantizes a normalized quaternion and positive uniform scale to a linear basis.
    pub fn from_rotation_scale(
        position: [i64; 3],
        rotation: SceneRotation,
        scale: i64,
    ) -> Result<Self, SceneValidationError> {
        rotation.validate()?;
        if !(1..=MAX_BASIS).contains(&scale) {
            return Err(SceneValidationError::ObjectTransformRange);
        }
        let SceneRotation { x, y, z, w } = rotation;
        let q = DQuat::from_array([x, y, z, w].map(|value| scalar(value) / MICRO)).normalize();
        let columns = (DMat3::from_quat(q) * scalar(scale)).to_cols_array_2d();
        let transform = Self::from_basis(position, quantize_columns(columns)?);
        transform.validate()?;
        Ok(transform)
    }

    /// Quantizes an affine matrix. `millimeters_per_unit` scales its translation only.
    pub fn from_matrix(
        matrix: Mat4,
        millimeters_per_unit: f64,
    ) -> Result<Self, SceneValidationError> {
        if !matrix.is_finite() || !millimeters_per_unit.is_finite() || millimeters_per_unit <= 0.0 {
            return Err(SceneValidationError::ObjectTransformRange);
        }
        if matrix.x_axis.w != 0.0
            || matrix.y_axis.w != 0.0
            || matrix.z_axis.w != 0.0
            || (matrix.w_axis.w - 1.0).abs() > 0.0
        {
            return Err(SceneValidationError::UnsupportedInput {
                part: "non-affine object matrix",
            });
        }
        let linear = matrix.as_dmat4();
        let columns = [linear.x_axis, linear.y_axis, linear.z_axis]
            .map(|axis| (axis.truncate() * MICRO).to_array());
        let position =
            quantize_vector((linear.w_axis.truncate() * millimeters_per_unit).to_array())?;
        let transform = Self::from_basis(position, quantize_columns(columns)?);
        transform.validate()?;
        Ok(transform)
    }

    /// Rejects out-of-range coefficients and bases that lose invertibility when
    /// quantized or converted to the GPU's float32 representation.
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        if self
            .basis_millionths
            .iter()
            .flatten()
            .any(|v| !(-MAX_BASIS..=MAX_BASIS).contains(v))
        {
            return Err(SceneValidationError::ObjectTransformRange);
        }
        let exact = determinant(self.basis_millionths);
        let float = self.linear().determinant();
        if exact == 0 || float == 0.0 || (exact < 0) != (float < 0.0) {
            return Err(SceneValidationError::SingularObjectTransform);
        }
        Ok(())
    }

    /// Winding reversal of a validated basis.
    pub fn mirrored(&self) -> bool {
        determinant(self.basis_millionths) < 0
    }

    /// True when the basis has equal lengths and perpendicular axes to within
    /// the rounding error of quantizing its components to millionths.
    pub fn is_uniform(&self) -> bool {
        let [a, b, c] = self
            .basis_millionths
            .map(|col| DVec3::from_array(col.map(scalar)));
        let [aa, bb, cc] = [a, b, c].map(DVec3::length_squared);
        let error = 4.0 * aa.max(bb).max(cc).sqrt();
        aa.max(bb).max(cc) - aa.min(bb).min(cc) <= error
            && a.dot(b).abs().max(a.dot(c).abs()).max(b.dot(c).abs()) <= error * 0.5
    }

    pub fn model_matrix(&self) -> Mat4 {
        let position = DVec3::from_array(self.position_millimeters.map(scalar)) / 1000.0;
        Mat4::from_mat3_translation(self.linear(), position.as_vec3())
    }

    fn linear(&self) -> Mat3 {
        let [x, y, z] = self
            .basis_millionths
            .map(|col| (DVec3::from_array(col.map(scalar)) / MICRO).as_vec3());
        Mat3::from_cols(x, y, z)
    }
}

fn determinant(basis: [[i64; 3]; 3]) -> i128 {
    let [a, b, c] = basis.map(|col| col.map(i128::from));
    a[0] * (b[1] * c[2] - b[2] * c[1])
        + a[1] * (b[2] * c[0] - b[0] * c[2])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

#[expect(
    clippy::cast_precision_loss,
    reason = "converts authored integers to rendering precision"
)]
fn scalar(value: i64) -> f64 {
    value as f64
}

fn quantize_columns([x, y, z]: [[f64; 3]; 3]) -> Result<[[i64; 3]; 3], SceneValidationError> {
    Ok([
        quantize_vector(x)?,
        quantize_vector(y)?,
        quantize_vector(z)?,
    ])
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "values are rounded and range checked before conversion"
)]
fn quantize_vector(vector: [f64; 3]) -> Result<[i64; 3], SceneValidationError> {
    let rounded = vector.map(f64::round);
    if !rounded.iter().all(|v| v.abs() <= MAX_QUANTIZED_POSITION) {
        return Err(SceneValidationError::ObjectTransformRange);
    }
    Ok(rounded.map(|v| v as i64))
}
