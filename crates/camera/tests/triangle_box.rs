use worldrunner_camera::triangle_touches_box;

const L: i32 = i32::MIN;
const H: i32 = i32::MAX;

fn assert_contact(triangle: [[i32; 3]; 3], min: [i32; 3], max: [i32; 3], expected: bool) {
    let [a, b, c] = triangle;
    for vertices in [triangle, [a, c, b]] {
        assert_eq!(
            triangle_touches_box(vertices, min, max),
            expected,
            "{vertices:?} vs {min:?}..={max:?}"
        );
    }
}

#[test]
fn overlapping_bounds_do_not_imply_contact() {
    let separated = [[0, 0, 0], [10, 0, 0], [0, 10, 0]];
    let collapsed = [[0, 10, 0], [10, 0, 0], [5, 5, 0]];
    assert_contact(separated, [7, 7, -1], [8, 8, 1], false);
    assert_contact(collapsed, [7, 7, -1], [8, 8, 1], false);
}

#[test]
fn separates_by_triangle_plane_and_counts_exact_plane_contact() {
    let triangle = [[9, 0, 0], [0, 9, 0], [0, 0, 9]];
    assert_contact(triangle, [0; 3], [2; 3], false);
    assert_contact(triangle, [0; 3], [3; 3], true);
    assert_contact(
        [[-50, -50, 1], [50, -50, 0], [0, 50, 1]],
        [0; 3],
        [10, 10, 1],
        true,
    );
}

#[test]
fn handles_full_i32_coordinates_without_overflow() {
    let triangle = [[L, L, 0], [H, L, 0], [L, H, 0]];
    assert_contact(triangle, [0; 3], [2; 3], false);
    assert_contact(triangle, [-1; 3], [0; 3], true);
}

#[test]
fn closed_contacts_include_corners_and_degenerate_segments() {
    assert_contact([[1, 1, 0], [2, 1, 0], [1, 2, 0]], [0; 3], [1; 3], true);
    assert_contact([[-1, 0, 0], [2, 0, 0], [2, 0, 0]], [0; 3], [1; 3], true);
    assert_contact([[2, 2, 2]; 3], [0; 3], [1; 3], false);
    assert_contact([[0, 0, 0]; 3], [0; 3], [0; 3], true);
    assert_contact([[0, 0, 1]; 3], [0; 3], [0; 3], false);
}

#[test]
fn inverted_bounds_are_empty_and_point_boxes_are_supported() {
    assert_contact(
        [[0, 0, 0], [3, 0, 0], [0, 3, 0]],
        [2, 0, 0],
        [1, 3, 0],
        false,
    );
    assert_contact(
        [[0, 0, 0], [2, 0, 0], [0, 2, 0]],
        [1, 1, 0],
        [1, 1, 0],
        true,
    );
}
