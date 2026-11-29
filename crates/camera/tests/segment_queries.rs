use glam::DVec3;
use worldrunner_camera::{Segment, ViewError};

const TOLERANCE: f64 = 1.0e-12;

fn segment(start: DVec3, end: DVec3) -> Segment {
    Segment::new(start, end).expect("finite segment")
}

fn along_x(from: f64, to: f64) -> Segment {
    segment(DVec3::new(from, 0.0, 0.0), DVec3::new(to, 0.0, 0.0))
}

fn assert_close(actual: DVec3, expected: DVec3) {
    assert!(
        actual.abs_diff_eq(expected, TOLERANCE),
        "{actual:?} != {expected:?}"
    );
}

const NON_FINITE: [f64; 3] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

mod construction {
    use super::*;

    #[test]
    fn rejects_non_finite_points() {
        for bad in NON_FINITE {
            let point = DVec3::new(0.0, bad, 0.0);
            assert_eq!(
                Segment::new(point, DVec3::ZERO),
                Err(ViewError::InvalidWorldPoint)
            );
            assert_eq!(
                Segment::new(DVec3::ZERO, point),
                Err(ViewError::InvalidWorldPoint)
            );
        }
    }

    #[test]
    fn rejects_a_vector_that_overflows() {
        let far = DVec3::splat(f64::MAX);
        assert_eq!(Segment::new(-far, far), Err(ViewError::InvalidWorldPoint));
    }

    #[test]
    fn keeps_its_end_points() {
        let s = segment(DVec3::new(1.0, 2.0, 3.0), DVec3::new(4.0, 5.0, 6.0));
        assert_eq!(s.start(), DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(s.end(), DVec3::new(4.0, 5.0, 6.0));
    }
}

mod closest_distance {
    use super::*;

    #[test]
    fn interior_projection_measures_perpendicular_distance() {
        let s = along_x(0.0, 10.0);
        assert!((s.closest_distance_to_point(DVec3::new(4.0, 3.0, 0.0)) - 3.0).abs() < TOLERANCE);
        assert!((s.closest_distance_to_point(DVec3::new(4.0, 0.0, 0.0))).abs() < TOLERANCE);
    }

    #[test]
    fn beyond_either_end_measures_distance_to_that_end() {
        let s = along_x(0.0, 10.0);
        assert!((s.closest_distance_to_point(DVec3::new(-3.0, 4.0, 0.0)) - 5.0).abs() < TOLERANCE);
        assert!((s.closest_distance_to_point(DVec3::new(13.0, 4.0, 0.0)) - 5.0).abs() < TOLERANCE);
    }

    #[test]
    fn zero_length_segment_measures_distance_to_its_point() {
        let s = along_x(2.0, 2.0);
        assert!((s.closest_distance_to_point(DVec3::new(2.0, 0.0, 6.0)) - 6.0).abs() < TOLERANCE);
    }

    #[test]
    fn non_finite_point_gives_a_non_finite_distance() {
        let s = along_x(0.0, 1.0);
        assert!(
            !s.closest_distance_to_point(DVec3::new(f64::NAN, 0.0, 0.0))
                .is_finite()
        );
    }
}

mod sphere {
    use super::*;

    const CENTER: DVec3 = DVec3::new(10.0, 0.0, 0.0);

    #[test]
    fn hit_reports_the_entry_point() {
        let hit = along_x(0.0, 20.0).intersect_sphere(CENTER, 2.0).unwrap();
        assert!((hit.t - 0.4).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(8.0, 0.0, 0.0));
    }

    #[test]
    fn miss_beside_the_sphere() {
        let s = segment(DVec3::new(0.0, 3.0, 0.0), DVec3::new(20.0, 3.0, 0.0));
        assert_eq!(s.intersect_sphere(CENTER, 2.0), None);
    }

    #[test]
    fn tangent_segment_touches_at_the_closest_point() {
        let s = segment(DVec3::new(0.0, 2.0, 0.0), DVec3::new(20.0, 2.0, 0.0));
        let hit = s.intersect_sphere(CENTER, 2.0).unwrap();
        assert!((hit.t - 0.5).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(10.0, 2.0, 0.0));
    }

    #[test]
    fn start_inside_hits_at_zero() {
        let hit = along_x(9.0, 30.0).intersect_sphere(CENTER, 2.0).unwrap();
        assert_eq!(hit.t.to_bits(), 0.0_f64.to_bits());
        assert_close(hit.point, DVec3::new(9.0, 0.0, 0.0));
    }

    #[test]
    fn end_inside_hits_at_the_surface() {
        let hit = along_x(0.0, 9.0).intersect_sphere(CENTER, 2.0).unwrap();
        assert!((hit.t - 8.0 / 9.0).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(8.0, 0.0, 0.0));
    }

    #[test]
    fn segment_ending_before_the_sphere_misses_though_its_ray_hits() {
        assert_eq!(along_x(0.0, 7.0).intersect_sphere(CENTER, 2.0), None);
    }

    #[test]
    fn segment_ending_exactly_on_the_surface_hits_at_one() {
        let hit = along_x(0.0, 8.0).intersect_sphere(CENTER, 2.0).unwrap();
        assert!((hit.t - 1.0).abs() < TOLERANCE);
    }

    #[test]
    fn segment_pointing_away_misses() {
        assert_eq!(along_x(0.0, -20.0).intersect_sphere(CENTER, 2.0), None);
    }

    #[test]
    fn zero_length_segment_is_point_containment() {
        let inside = along_x(10.5, 10.5).intersect_sphere(CENTER, 2.0).unwrap();
        assert_eq!(inside.t.to_bits(), 0.0_f64.to_bits());
        assert_close(inside.point, DVec3::new(10.5, 0.0, 0.0));
        assert!(along_x(13.0, 13.0).intersect_sphere(CENTER, 2.0).is_none());
        assert!(along_x(12.0, 12.0).intersect_sphere(CENTER, 2.0).is_some());
    }

    #[test]
    fn zero_radius_hits_only_through_the_center() {
        assert!(along_x(0.0, 20.0).intersect_sphere(CENTER, 0.0).is_some());
        let off = segment(DVec3::new(0.0, 0.1, 0.0), DVec3::new(20.0, 0.1, 0.0));
        assert!(off.intersect_sphere(CENTER, 0.0).is_none());
    }

    #[test]
    fn non_finite_or_negative_sphere_is_empty() {
        let s = along_x(0.0, 20.0);
        for bad in NON_FINITE {
            assert_eq!(s.intersect_sphere(DVec3::new(bad, 0.0, 0.0), 2.0), None);
            assert_eq!(s.intersect_sphere(CENTER, bad), None);
        }
        assert_eq!(s.intersect_sphere(CENTER, -2.0), None);
    }
}

mod aabb {
    use super::*;

    const MIN: DVec3 = DVec3::new(4.0, -1.0, -1.0);
    const MAX: DVec3 = DVec3::new(6.0, 1.0, 1.0);

    #[test]
    fn hit_reports_the_entry_face() {
        let hit = along_x(0.0, 10.0).intersect_aabb(MIN, MAX).unwrap();
        assert!((hit.t - 0.4).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(4.0, 0.0, 0.0));
    }

    #[test]
    fn hit_from_the_far_side_enters_through_the_far_face() {
        let hit = along_x(10.0, 0.0).intersect_aabb(MIN, MAX).unwrap();
        assert!((hit.t - 0.4).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(6.0, 0.0, 0.0));
    }

    #[test]
    fn diagonal_hit() {
        let s = segment(DVec3::new(0.0, -5.0, 0.0), DVec3::new(10.0, 5.0, 0.0));
        let hit = s.intersect_aabb(MIN, MAX).unwrap();
        assert!((hit.t - 0.4).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(4.0, -1.0, 0.0));
    }

    #[test]
    fn miss_beside_the_box() {
        let s = segment(DVec3::new(0.0, 2.0, 0.0), DVec3::new(10.0, 2.0, 0.0));
        assert_eq!(s.intersect_aabb(MIN, MAX), None);
        let diagonal = segment(DVec3::new(0.0, 3.0, 0.0), DVec3::new(10.0, 8.0, 0.0));
        assert_eq!(diagonal.intersect_aabb(MIN, MAX), None);
    }

    #[test]
    fn tangent_face_and_corner_contacts_count() {
        let face = segment(DVec3::new(0.0, 1.0, 0.0), DVec3::new(10.0, 1.0, 0.0));
        assert!((face.intersect_aabb(MIN, MAX).unwrap().t - 0.4).abs() < TOLERANCE);
        let corner = segment(DVec3::new(0.0, -3.0, 0.0), DVec3::new(8.0, 5.0, 0.0));
        let hit = corner.intersect_aabb(MIN, MAX).unwrap();
        assert_close(hit.point, DVec3::new(4.0, 1.0, 0.0));
    }

    #[test]
    fn start_inside_hits_at_zero() {
        let hit = along_x(5.0, 20.0).intersect_aabb(MIN, MAX).unwrap();
        assert_eq!(hit.t.to_bits(), 0.0_f64.to_bits());
        assert_close(hit.point, DVec3::new(5.0, 0.0, 0.0));
    }

    #[test]
    fn end_inside_hits_at_the_entry_face() {
        let hit = along_x(0.0, 5.0).intersect_aabb(MIN, MAX).unwrap();
        assert!((hit.t - 0.8).abs() < TOLERANCE);
        assert_close(hit.point, DVec3::new(4.0, 0.0, 0.0));
    }

    #[test]
    fn segment_ending_before_the_box_misses_though_its_ray_hits() {
        assert_eq!(along_x(0.0, 3.5).intersect_aabb(MIN, MAX), None);
    }

    #[test]
    fn segment_parallel_to_a_slab_outside_it_misses() {
        let s = segment(DVec3::new(0.0, 0.0, 1.5), DVec3::new(10.0, 0.0, 1.5));
        assert_eq!(s.intersect_aabb(MIN, MAX), None);
    }

    #[test]
    fn zero_length_segment_is_point_containment() {
        let inside = along_x(5.0, 5.0).intersect_aabb(MIN, MAX).unwrap();
        assert_eq!(inside.t.to_bits(), 0.0_f64.to_bits());
        assert_close(inside.point, DVec3::new(5.0, 0.0, 0.0));
        assert!(along_x(4.0, 4.0).intersect_aabb(MIN, MAX).is_some());
        assert!(along_x(3.0, 3.0).intersect_aabb(MIN, MAX).is_none());
    }

    #[test]
    fn degenerate_flat_box_is_still_hit() {
        let flat_max = DVec3::new(6.0, 1.0, -1.0);
        let s = segment(DVec3::new(5.0, 0.0, 3.0), DVec3::new(5.0, 0.0, -3.0));
        let hit = s.intersect_aabb(MIN, flat_max).unwrap();
        assert!((hit.t - 4.0 / 6.0).abs() < TOLERANCE);
    }

    #[test]
    fn non_finite_or_inverted_box_is_empty() {
        let s = along_x(0.0, 10.0);
        for bad in NON_FINITE {
            assert_eq!(s.intersect_aabb(DVec3::new(bad, -1.0, -1.0), MAX), None);
            assert_eq!(s.intersect_aabb(MIN, DVec3::new(6.0, bad, 1.0)), None);
        }
        assert_eq!(s.intersect_aabb(MAX, MIN), None);
    }
}

mod triangle {
    use super::*;

    // Counter-clockwise seen from +Z, so the winding normal is +Z.
    const A: DVec3 = DVec3::new(0.0, 0.0, 0.0);
    const B: DVec3 = DVec3::new(4.0, 0.0, 0.0);
    const C: DVec3 = DVec3::new(0.0, 4.0, 0.0);

    fn down_at(x: f64, y: f64) -> Segment {
        segment(DVec3::new(x, y, 2.0), DVec3::new(x, y, -2.0))
    }

    fn up_at(x: f64, y: f64) -> Segment {
        segment(DVec3::new(x, y, -2.0), DVec3::new(x, y, 2.0))
    }

    #[test]
    fn front_face_hit_reports_point_and_winding_normal() {
        let hit = down_at(1.0, 1.0).intersect_triangle(A, B, C).unwrap();
        assert!((hit.hit.t - 0.5).abs() < TOLERANCE);
        assert_close(hit.hit.point, DVec3::new(1.0, 1.0, 0.0));
        assert_close(hit.normal, DVec3::Z);
        assert!(hit.front_face);
    }

    #[test]
    fn back_face_hit_keeps_the_same_normal_and_clears_the_front_flag() {
        let hit = up_at(1.0, 1.0).intersect_triangle(A, B, C).unwrap();
        assert!((hit.hit.t - 0.5).abs() < TOLERANCE);
        assert_close(hit.normal, DVec3::Z);
        assert!(!hit.front_face);
    }

    #[test]
    fn reversed_winding_flips_the_normal() {
        let hit = down_at(1.0, 1.0).intersect_triangle(A, C, B).unwrap();
        assert_close(hit.normal, DVec3::NEG_Z);
        assert!(!hit.front_face);
    }

    #[test]
    fn oblique_hit_interpolates_along_the_segment() {
        let s = segment(DVec3::new(-1.0, 1.0, 1.0), DVec3::new(3.0, 1.0, -3.0));
        let hit = s.intersect_triangle(A, B, C).unwrap();
        assert!((hit.hit.t - 0.25).abs() < TOLERANCE);
        assert_close(hit.hit.point, DVec3::new(0.0, 1.0, 0.0));
    }

    #[test]
    fn miss_beside_the_triangle() {
        assert!(down_at(3.0, 3.0).intersect_triangle(A, B, C).is_none());
        assert!(down_at(-0.5, 1.0).intersect_triangle(A, B, C).is_none());
        assert!(down_at(1.0, -0.5).intersect_triangle(A, B, C).is_none());
    }

    #[test]
    fn edges_and_corners_count_as_inside() {
        for (x, y) in [(2.0, 0.0), (0.0, 2.0), (2.0, 2.0), (0.0, 0.0), (4.0, 0.0)] {
            assert!(
                down_at(x, y).intersect_triangle(A, B, C).is_some(),
                "({x}, {y})"
            );
        }
    }

    #[test]
    fn segment_ending_before_the_plane_misses_though_its_ray_hits() {
        let s = segment(DVec3::new(1.0, 1.0, 2.0), DVec3::new(1.0, 1.0, 0.5));
        assert!(s.intersect_triangle(A, B, C).is_none());
    }

    #[test]
    fn segment_starting_past_the_plane_misses() {
        let s = segment(DVec3::new(1.0, 1.0, -0.5), DVec3::new(1.0, 1.0, -2.0));
        assert!(s.intersect_triangle(A, B, C).is_none());
    }

    #[test]
    fn segment_ending_on_the_plane_hits_at_one() {
        let s = segment(DVec3::new(1.0, 1.0, 2.0), DVec3::new(1.0, 1.0, 0.0));
        let hit = s.intersect_triangle(A, B, C).unwrap();
        assert!((hit.hit.t - 1.0).abs() < TOLERANCE);
    }

    #[test]
    fn segment_starting_on_the_plane_hits_at_zero() {
        let s = segment(DVec3::new(1.0, 1.0, 0.0), DVec3::new(1.0, 1.0, -2.0));
        let hit = s.intersect_triangle(A, B, C).unwrap();
        assert_eq!(hit.hit.t.to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn segment_parallel_to_the_plane_misses_even_when_coplanar() {
        let above = segment(DVec3::new(-1.0, 1.0, 1.0), DVec3::new(5.0, 1.0, 1.0));
        assert!(above.intersect_triangle(A, B, C).is_none());
        let coplanar = segment(DVec3::new(-1.0, 1.0, 0.0), DVec3::new(5.0, 1.0, 0.0));
        assert!(coplanar.intersect_triangle(A, B, C).is_none());
    }

    #[test]
    fn zero_length_segment_never_hits() {
        let s = segment(DVec3::new(1.0, 1.0, 0.0), DVec3::new(1.0, 1.0, 0.0));
        assert!(s.intersect_triangle(A, B, C).is_none());
    }

    #[test]
    fn zero_area_triangle_is_never_hit() {
        let collinear = DVec3::new(2.0, 0.0, 0.0);
        assert!(
            down_at(1.0, 0.0)
                .intersect_triangle(A, B, collinear)
                .is_none()
        );
        assert!(down_at(0.0, 0.0).intersect_triangle(A, A, A).is_none());
    }

    #[test]
    fn non_finite_triangle_is_empty() {
        let s = down_at(1.0, 1.0);
        for bad in NON_FINITE {
            assert!(
                s.intersect_triangle(A, B, DVec3::new(0.0, bad, 0.0))
                    .is_none()
            );
            assert!(
                s.intersect_triangle(DVec3::new(bad, 0.0, 0.0), B, C)
                    .is_none()
            );
        }
    }
}
