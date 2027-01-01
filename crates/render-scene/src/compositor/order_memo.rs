//! The pass orders a renderer has worked out, kept between frames.
//!
//! A frame with game passes is planned every time, because a game's plan is host code. What that
//! plan gives the ordering graph seldom changes, and the graph's answer depends on nothing else.
use worldrunner_render_post::{GraphError, GraphInput, GraphPass, order};

/// The orders of one renderer.
#[derive(Clone, Debug, Default)]
pub(crate) struct OrderMemo {
    latest: Vec<GraphPass>,
    #[cfg(test)]
    computed: u64,
}

impl OrderMemo {
    /// The order of `input`.
    ///
    /// # Errors
    /// The refusal of the ordering graph.
    pub(crate) fn order(&mut self, input: &GraphInput<'_>) -> Result<&[GraphPass], GraphError> {
        #[cfg(test)]
        {
            self.computed += 1;
        }
        self.latest = order(input)?;
        Ok(&self.latest)
    }

    /// How many times the graph was asked.
    #[cfg(test)]
    pub(crate) const fn computed(&self) -> u64 {
        self.computed
    }
}

#[cfg(test)]
#[path = "order_memo_tests.rs"]
mod tests;
