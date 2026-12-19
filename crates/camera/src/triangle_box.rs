//! Exact contact between an integer triangle and a closed integer AABB.
//!
//! Widen before subtraction: each edge component has magnitude below 2^32,
//! each cross product component below 2^65 and each projection below 2^98.
//! All intermediate values therefore fit in i128.

/// Returns whether a triangle touches the closed, ordered axis-aligned box in the same frame.
///
/// An inverted box is empty. Face, edge, corner and point contacts count, and either winding
/// gives the same result. Collinear and repeated vertices are treated as a segment or point.
pub fn triangle_touches_box(triangle: [[i32; 3]; 3], min: [i32; 3], max: [i32; 3]) -> bool {
    // A separating axis is a face normal or the cross product of two edges.
    // Check the three box normals directly before computing any products.
    for i in 0..3 {
        if min[i] > max[i]
            || triangle.iter().all(|p| p[i] < min[i])
            || triangle.iter().all(|p| p[i] > max[i])
        {
            return false;
        }
    }

    let points = triangle.map(widen);
    let [a, b, c] = points;
    let edges = [subtract(b, a), subtract(c, b), subtract(a, c)];
    let min = widen(min);
    let max = widen(max);
    let normal = cross(edges[0], edges[1]);
    if separates(normal, &points, min, max) {
        return false;
    }
    let box_axes = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
    !edges.iter().any(|&edge| {
        box_axes
            .iter()
            .any(|&axis| separates(cross(edge, axis), &points, min, max))
    })
}

fn widen(point: [i32; 3]) -> [i128; 3] {
    point.map(i128::from)
}

fn subtract(left: [i128; 3], right: [i128; 3]) -> [i128; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn cross(left: [i128; 3], right: [i128; 3]) -> [i128; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn dot(left: [i128; 3], right: [i128; 3]) -> i128 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn separates(axis: [i128; 3], triangle: &[[i128; 3]; 3], min: [i128; 3], max: [i128; 3]) -> bool {
    if axis == [0; 3] {
        return false;
    }
    let [a, b, c] = triangle.map(|point| dot(point, axis));
    let mut box_min = 0;
    let mut box_max = 0;
    for i in 0..3 {
        let lo = min[i] * axis[i];
        let hi = max[i] * axis[i];
        box_min += lo.min(hi);
        box_max += lo.max(hi);
    }
    a.max(b).max(c) < box_min || box_max < a.min(b).min(c)
}
