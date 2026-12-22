use crate::draw::outside_clip;

#[test]
fn clip_rejection_keeps_straddling_and_near_plane_bounds() {
    let matrix = glam::Mat4::IDENTITY;
    let outside = [
        glam::Vec3::new(2.0, -0.2, 0.2),
        glam::Vec3::new(3.0, 0.2, 0.8),
    ];
    let straddling = [
        glam::Vec3::new(0.8, -0.2, 0.2),
        glam::Vec3::new(1.2, 0.2, 0.8),
    ];
    let toward_light = [
        glam::Vec3::new(-0.2, -0.2, -2.0),
        glam::Vec3::new(0.2, 0.2, 0.8),
    ];

    assert!(outside_clip(matrix, outside));
    assert!(!outside_clip(matrix, straddling));
    assert!(!outside_clip(matrix, toward_light));
}
