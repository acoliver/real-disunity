#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Misses {
    pub(super) pages: bool,
    pub(super) geometry: bool,
}

pub(crate) enum ScreenRoute<K> {
    Stock,
    Retained(PriorScreenRange<K>),
}

pub(crate) struct PriorScreenRange<K> {
    backing: K,
    mip: u32,
    layer: u32,
    all_aspect: bool,
}

impl<K: PartialEq> ScreenRoute<K> {
    pub(super) fn offer_matches(&self, offered: Option<(&K, bool)>) -> bool {
        match (self, offered) {
            (Self::Stock, None) => true,
            (Self::Retained(expected), Some((backing, submitted))) => {
                expected.backing == *backing
                    && expected.mip == 0
                    && expected.layer == 0
                    && expected.all_aspect
                    && submitted
            }
            _ => false,
        }
    }

    pub(super) fn plan_matches(
        &self,
        show: Option<(&K, bool)>,
        writes: bool,
        misses: Misses,
    ) -> bool {
        match (self, show) {
            (Self::Stock, None) => true,
            (Self::Retained(expected), Some((backing, retained))) => {
                retained
                    && backing == &expected.backing
                    && expected.mip == 0
                    && expected.layer == 0
                    && expected.all_aspect
                    && !writes
                    && !misses.pages
                    && !misses.geometry
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Misses, PriorScreenRange, ScreenRoute};

    fn retained_route(backing: u64) -> ScreenRoute<u64> {
        retained_route_with_range(backing, 0, 0, true)
    }

    fn retained_route_with_range(
        backing: u64,
        mip: u32,
        layer: u32,
        all_aspect: bool,
    ) -> ScreenRoute<u64> {
        ScreenRoute::Retained(PriorScreenRange {
            backing,
            mip,
            layer,
            all_aspect,
        })
    }

    #[test]
    fn stock_route_requires_no_offer_and_no_actual_show() {
        let route = ScreenRoute::<u64>::Stock;
        assert!(route.offer_matches(None));
        assert!(!route.offer_matches(Some((&11, false))));
        assert!(route.plan_matches(None, false, Misses::default()));
        assert!(!route.plan_matches(Some((&11, false)), false, Misses::default()));
    }

    #[test]
    fn retained_route_requires_watched_backing_and_clean_retained_plan() {
        let route = retained_route(11);
        assert!(route.offer_matches(Some((&11, true))));
        assert!(!route.offer_matches(Some((&12, true))));
        assert!(!route.offer_matches(Some((&11, false))));
        assert!(!route.offer_matches(None));
        for wrong_range in [
            retained_route_with_range(11, 1, 0, true),
            retained_route_with_range(11, 0, 1, true),
            retained_route_with_range(11, 0, 0, false),
        ] {
            assert!(!wrong_range.offer_matches(Some((&11, true))));
            assert!(!wrong_range.plan_matches(Some((&11, true)), false, Misses::default()));
        }

        assert!(route.plan_matches(Some((&11, true)), false, Misses::default()));
        assert!(!route.plan_matches(Some((&12, true)), false, Misses::default()));
        assert!(!route.plan_matches(Some((&11, false)), false, Misses::default()));
        assert!(!route.plan_matches(Some((&11, true)), true, Misses::default()));
        assert!(!route.plan_matches(
            Some((&11, true)),
            false,
            Misses {
                pages: true,
                geometry: false,
            }
        ));
        assert!(!route.plan_matches(
            Some((&11, true)),
            false,
            Misses {
                pages: false,
                geometry: true,
            }
        ));
    }
}
