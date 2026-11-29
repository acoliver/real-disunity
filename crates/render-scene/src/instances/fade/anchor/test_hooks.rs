//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Anchor {
    /// The middle of the reference point's intervals.
    pub fn middle(self) -> Vec3 {
        Vec3::from_array(self.center.map(|span| span.lo * 0.5 + span.hi * 0.5))
    }
}

impl Estimate {
    pub fn bounds(self) -> [f64; 2] {
        [self.distance - self.margin, self.distance + self.margin]
    }
}
