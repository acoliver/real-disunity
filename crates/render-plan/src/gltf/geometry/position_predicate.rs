use glam::Vec3;
use num_bigint::BigInt;

pub(super) enum Change {
    None,
    Collapsed,
    Reversed,
}

pub(super) fn classify(source: [Vec3; 3], packed: [[i64; 3]; 3]) -> Change {
    let source = source.map(|p| p.to_array().map(dyadic));
    let exponent = source
        .iter()
        .flatten()
        .filter(|&&(m, _)| m != 0)
        .map(|&(_, e)| e)
        .min()
        .unwrap_or(0);
    let aligned = source.map(|p| p.map(|(m, e)| (m, (e - exponent).max(0))));
    classify_small(aligned, packed).unwrap_or_else(|| classify_wide(aligned, packed))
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

fn classify_small(source: [[(i32, i32); 3]; 3], packed: [[i64; 3]; 3]) -> Option<Change> {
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
    let before = cross(&first, &second, |a, b, c, d| a * b - c * d);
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

fn classify_wide(source: [[(i32, i32); 3]; 3], packed: [[i64; 3]; 3]) -> Change {
    let source = source.map(|p| p.map(|(m, shift)| BigInt::from(m) << shift));
    let (first, second) = edges(source);
    let before = cross(&first, &second, |a, b, c, d| a * b - c * d);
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
