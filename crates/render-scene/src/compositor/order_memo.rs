//! The pass orders a renderer has worked out, kept between frames.
//!
//! A frame with game passes is planned every time, because a game's plan is host code. What that
//! plan gives the ordering graph seldom changes, and the graph's answer depends on nothing else.
use worldrunner_render_post::{
    GameNode, GraphError, GraphInput, GraphPass, ResourceRef, StockNode, order,
};

/// Orders kept: a renderer alternates between a few frame shapes and their depth prefixes.
const ORDERS: usize = 8;

/// An order and everything the graph was given for it.
#[derive(Clone, Debug)]
struct Remembered {
    stock: Vec<StockNode>,
    game: Vec<GameNode>,
    color: Option<ResourceRef>,
    depth: Option<ResourceRef>,
    kept: Vec<ResourceRef>,
    order: Vec<GraphPass>,
}

impl Remembered {
    fn new(input: &GraphInput<'_>, order: Vec<GraphPass>) -> Self {
        let GraphInput {
            stock,
            game,
            color,
            depth,
            kept,
        } = *input;
        Self {
            stock: stock.to_vec(),
            game: game.to_vec(),
            color,
            depth,
            kept: kept.to_vec(),
            order,
        }
    }

    fn answers(&self, input: &GraphInput<'_>) -> bool {
        // Names every field, so a new one cannot be left out of the comparison.
        let GraphInput {
            stock,
            game,
            color,
            depth,
            kept,
        } = *input;
        self.stock == stock
            && self.game == game
            && self.color == color
            && self.depth == depth
            && self.kept == kept
    }
}

/// The orders of one renderer, most recently used first.
#[derive(Clone, Debug, Default)]
pub(crate) struct OrderMemo {
    entries: Vec<Remembered>,
    #[cfg(test)]
    computed: u64,
}

impl OrderMemo {
    /// The order of `input`, from the graph only when no equal input is remembered. A refusal is
    /// not remembered.
    ///
    /// # Errors
    /// The refusal of the ordering graph.
    pub(crate) fn order(&mut self, input: &GraphInput<'_>) -> Result<&[GraphPass], GraphError> {
        if let Some(index) = self.entries.iter().position(|entry| entry.answers(input)) {
            self.entries[..=index].rotate_right(1);
        } else {
            #[cfg(test)]
            {
                self.computed += 1;
            }
            let order = order(input)?;
            self.entries.truncate(ORDERS - 1);
            self.entries.insert(0, Remembered::new(input, order));
        }
        Ok(&self.entries[0].order)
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
