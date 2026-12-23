#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    AtlasWriter,
    AtlasCopy,
    PreOverlayCopy,
    RedPortableDraw,
    AtlasDraw,
    StandInDraw,
    YellowPortableDraw,
    TerminalCopy,
}

pub(crate) fn verify_baseline_order(steps: &[Step]) -> Result<(), &'static str> {
    use Step::*;
    match steps {
        [
            PreOverlayCopy,
            RedPortableDraw,
            StandInDraw,
            YellowPortableDraw,
            TerminalCopy,
        ] => Ok(()),
        [_, _, _, _, _] => Err("dispatch order"),
        _ => Err("dispatch count"),
    }
}

// One append-only trace preserves command order across the different observers.
pub(crate) fn verify_dispatch_order(steps: &[Step]) -> Result<(), &'static str> {
    use Step::*;
    match steps {
        [
            AtlasWriter,
            AtlasCopy,
            PreOverlayCopy,
            RedPortableDraw,
            AtlasDraw,
            YellowPortableDraw,
            TerminalCopy,
        ] => Ok(()),
        [_, _, _, _, _, _, _] => Err("dispatch order"),
        _ => Err("dispatch count"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Step::*, *};

    const EXPECTED: [Step; 7] = [
        AtlasWriter,
        AtlasCopy,
        PreOverlayCopy,
        RedPortableDraw,
        AtlasDraw,
        YellowPortableDraw,
        TerminalCopy,
    ];

    const BASELINE: [Step; 5] = [
        PreOverlayCopy,
        RedPortableDraw,
        StandInDraw,
        YellowPortableDraw,
        TerminalCopy,
    ];

    #[test]
    fn accepts_baseline_without_an_authored_atlas() {
        assert_eq!(verify_baseline_order(&BASELINE), Ok(()));
    }

    #[test]
    fn routes_cannot_substitute_for_each_other() {
        assert_eq!(verify_dispatch_order(&BASELINE), Err("dispatch count"));
        assert_eq!(verify_baseline_order(&EXPECTED), Err("dispatch count"));
        let mut baseline = BASELINE;
        baseline[2] = AtlasDraw;
        assert_eq!(verify_baseline_order(&baseline), Err("dispatch order"));
        let mut measured = EXPECTED;
        measured[4] = StandInDraw;
        assert_eq!(verify_dispatch_order(&measured), Err("dispatch order"));
    }

    #[test]
    fn baseline_refuses_each_omission_and_any_extra_role() {
        for index in 0..BASELINE.len() {
            let mut trace = BASELINE.to_vec();
            trace.remove(index);
            assert_eq!(verify_baseline_order(&trace), Err("dispatch count"));
        }
        for step in [AtlasWriter, AtlasCopy, TerminalCopy] {
            let mut trace = BASELINE.to_vec();
            trace.push(step);
            assert_eq!(verify_baseline_order(&trace), Err("dispatch count"));
        }
    }

    #[test]
    fn baseline_refuses_each_swap_or_duplicate_at_the_expected_length() {
        for first in 0..BASELINE.len() {
            let mut duplicate = BASELINE;
            duplicate[first] = BASELINE[(first + 1) % BASELINE.len()];
            assert_eq!(verify_baseline_order(&duplicate), Err("dispatch order"));
            for second in first + 1..BASELINE.len() {
                let mut reordered = BASELINE;
                reordered.swap(first, second);
                assert_eq!(verify_baseline_order(&reordered), Err("dispatch order"));
            }
        }
    }

    #[test]
    fn accepts_the_original_sequence() {
        assert_eq!(verify_dispatch_order(&EXPECTED), Ok(()));
    }

    #[test]
    fn refuses_a_collapsed_overlay() {
        for draw in [RedPortableDraw, AtlasDraw, YellowPortableDraw] {
            assert_eq!(
                verify_dispatch_order(&[
                    AtlasWriter,
                    AtlasCopy,
                    PreOverlayCopy,
                    draw,
                    TerminalCopy
                ]),
                Err("dispatch count")
            );
        }
    }

    #[test]
    fn refuses_every_missing_dispatch() {
        for index in 0..EXPECTED.len() {
            let mut trace = EXPECTED.to_vec();
            trace.remove(index);
            assert_eq!(
                verify_dispatch_order(&trace),
                Err("dispatch count"),
                "{index}"
            );
        }
    }

    #[test]
    fn refuses_duplicate_dispatch_despite_expected_count() {
        for index in 0..EXPECTED.len() {
            let mut trace = EXPECTED;
            trace[index] = EXPECTED[(index + 1) % EXPECTED.len()];
            assert_eq!(
                verify_dispatch_order(&trace),
                Err("dispatch order"),
                "{index}"
            );
        }
    }

    #[test]
    fn refuses_every_reordered_pair_even_when_presence_is_unchanged() {
        for first in 0..EXPECTED.len() {
            for second in first + 1..EXPECTED.len() {
                let mut trace = EXPECTED;
                trace.swap(first, second);
                assert_eq!(
                    verify_dispatch_order(&trace),
                    Err("dispatch order"),
                    "{first}, {second}"
                );
            }
        }
    }

    #[test]
    fn refuses_complete_prefix_with_later_dispatch() {
        let mut trace = EXPECTED.to_vec();
        trace.push(TerminalCopy);
        assert_eq!(verify_dispatch_order(&trace), Err("dispatch count"));
    }
}
