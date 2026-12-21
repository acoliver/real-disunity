use glam::DVec3;

mod box3;
mod completeness;
mod queries;
mod segment;

fn bits(v: DVec3) -> [u64; 3] {
    v.to_array().map(f64::to_bits)
}
