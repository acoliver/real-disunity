use glam::{DVec3, Vec3};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

pub(super) enum Change {
    None,
    Collapsed,
    Reversed,
}

pub(super) fn classify(source: [Vec3; 3], packed: [[i64; 3]; 3]) -> Change {
    let (aligned, _) = align(source);
    classify_small(aligned, packed).unwrap_or_else(|| classify_wide(aligned, packed))
}

pub(in crate::gltf) fn source_cross(source: [Vec3; 3]) -> DVec3 {
    let (aligned, exponent) = align(source);
    let cross = if let Some(small) = small_cross(aligned) {
        small.map(|n| n.to_f64().expect("i128 cross products fit in f64"))
    } else {
        wide_cross(aligned).map(|n| n.to_f64().expect("aligned f32 cross products fit in f64"))
    };
    DVec3::from_array(cross) * 2.0_f64.powi(2 * exponent)
}

pub(in crate::gltf) fn source_derivative_numerators(
    source: [Vec3; 3],
    [first, second]: [[f64; 2]; 2],
) -> (DVec3, DVec3) {
    let (aligned, exponent) = align(source);
    (
        weighted_edges(aligned, exponent, [second[1], first[1]]),
        -weighted_edges(aligned, exponent, [second[0], first[0]]),
    )
}

fn weighted_edges(source: [[(i32, i32); 3]; 3], exponent: i32, weights: [f64; 2]) -> DVec3 {
    let weights = weights.map(weight_dyadic);
    let weight_exponent = weights
        .iter()
        .filter(|&&(mantissa, _)| mantissa != 0)
        .map(|&(_, exponent)| exponent)
        .min()
        .unwrap_or(0);
    let weights = weights.map(|(m, e)| (m, (e - weight_exponent).max(0)));
    let lanes = std::array::from_fn(|i| {
        let points = source.map(|p| p[i]);
        if let Some(value) = small_weighted_edges(points, weights) {
            return value.to_f64().expect("i128 numerator fits in f64");
        }
        let [origin, first, second] = points.map(|(m, shift)| BigInt::from(m) << shift);
        let [u, v] = weights.map(|(m, shift)| BigInt::from(m) << shift);
        ((first - &origin) * u - (second - origin) * v)
            .to_f64()
            .expect("aligned derivative numerator fits in f64")
    });
    DVec3::from_array(lanes) * 2.0_f64.powi(exponent + weight_exponent)
}

fn small_weighted_edges(points: [(i32, i32); 3], weights: [(i64, i32); 2]) -> Option<i128> {
    fn shift(m: i64, shift: i32) -> Option<i128> {
        if m == 0 {
            return Some(0);
        }
        let bits = (64 - m.unsigned_abs().leading_zeros()).cast_signed();
        // Leave a sign bit and a bit for subtracting two coordinates.
        (bits + shift <= 126).then(|| i128::from(m) << shift)
    }
    let [Some(origin), Some(first), Some(second)] = points.map(|(m, e)| shift(i64::from(m), e))
    else {
        return None;
    };
    let [u, v] = weights.map(|(m, e)| shift(m, e));
    ((first - origin).checked_mul(u?)?).checked_sub((second - origin).checked_mul(v?)?)
}

fn weight_dyadic(value: f64) -> (i64, i32) {
    let bits = value.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = (bits & 0x000f_ffff_ffff_ffff).cast_signed();
    let mantissa = if biased == 0 {
        fraction
    } else {
        (1 << 52) | fraction
    };
    let zeros = mantissa.trailing_zeros().min(52);
    let signed = if value.is_sign_negative() {
        -mantissa
    } else {
        mantissa
    };
    (
        signed >> zeros,
        biased.max(1) - 1023 - 52 + zeros.cast_signed(),
    )
}

fn align(source: [Vec3; 3]) -> ([[(i32, i32); 3]; 3], i32) {
    let source = source.map(|p| p.to_array().map(dyadic));
    let exponent = source
        .iter()
        .flatten()
        .filter(|&&(m, _)| m != 0)
        .map(|&(_, e)| e)
        .min()
        .unwrap_or(0);
    (
        source.map(|p| p.map(|(m, e)| (m, (e - exponent).max(0)))),
        exponent,
    )
}

fn dyadic(value: f32) -> (i32, i32) {
    let bits = value.to_bits();
    let biased = ((bits >> 23) & 0xff).cast_signed();
    let fraction = (bits & 0x7f_ffff).cast_signed();
    let mantissa = if biased == 0 {
        fraction
    } else {
        (1 << 23) | fraction
    };
    let signed = if value.is_sign_negative() {
        -mantissa
    } else {
        mantissa
    };
    (signed, biased.max(1) - 127 - 23)
}

fn small_cross(source: [[(i32, i32); 3]; 3]) -> Option<[i128; 3]> {
    // Coordinates with at most 61 magnitude bits leave room for edge subtraction
    // and a difference of two edge products. The packed range is wider.
    if source.iter().flatten().any(|&(m, shift)| {
        m != 0 && (32 - m.unsigned_abs().leading_zeros()).cast_signed() + shift > 61
    }) {
        return None;
    }
    let source =
        source.map(|p| p.map(|(m, shift)| if m == 0 { 0 } else { i128::from(m) << shift }));
    let (first, second) = edges(source);
    Some(cross(&first, &second, |a, b, c, d| a * b - c * d))
}

fn classify_small(source: [[(i32, i32); 3]; 3], packed: [[i64; 3]; 3]) -> Option<Change> {
    let before = small_cross(source)?;
    if before == [0; 3] {
        return Some(Change::None);
    }
    let (first, second) = edges(packed.map(|p| p.map(i128::from)));
    let after = cross(&first, &second, |a, b, c, d| {
        a.checked_mul(*b)?.checked_sub(c.checked_mul(*d)?)
    });
    let [x, y, z] = after;
    let after = [x?, y?, z?];
    if after == [0; 3] {
        return Some(Change::Collapsed);
    }
    let dot = before
        .into_iter()
        .zip(after)
        .try_fold(0_i128, |sum, (a, b)| sum.checked_add(a.checked_mul(b)?))?;
    Some(if dot < 0 {
        Change::Reversed
    } else {
        Change::None
    })
}

fn wide_cross(source: [[(i32, i32); 3]; 3]) -> [BigInt; 3] {
    let source = source.map(|p| p.map(|(m, shift)| BigInt::from(m) << shift));
    let (first, second) = edges(source);
    cross(&first, &second, |a, b, c, d| a * b - c * d)
}

fn classify_wide(source: [[(i32, i32); 3]; 3], packed: [[i64; 3]; 3]) -> Change {
    let before = wide_cross(source);
    if before.iter().all(|n| n.sign() == num_bigint::Sign::NoSign) {
        return Change::None;
    }
    let (first, second) = edges(packed.map(|p| p.map(BigInt::from)));
    let after = cross(&first, &second, |a, b, c, d| a * b - c * d);
    if after.iter().all(|n| n.sign() == num_bigint::Sign::NoSign) {
        return Change::Collapsed;
    }
    let dot: BigInt = before.into_iter().zip(after).map(|(a, b)| a * b).sum();
    if dot.sign() == num_bigint::Sign::Minus {
        Change::Reversed
    } else {
        Change::None
    }
}

fn edges<T>([o, a, b]: [[T; 3]; 3]) -> ([T; 3], [T; 3])
where
    for<'a> &'a T: std::ops::Sub<Output = T>,
{
    (
        std::array::from_fn(|i| &a[i] - &o[i]),
        std::array::from_fn(|i| &b[i] - &o[i]),
    )
}

fn cross<T, U>(a: &[T; 3], b: &[T; 3], det: impl Fn(&T, &T, &T, &T) -> U) -> [U; 3] {
    std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        det(&a[j], &b[k], &a[k], &b[j])
    })
}
