use super::{PassEntry, ResourceRef};
use std::fmt;

/// Stable identity of a game feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GameFeatureId(pub &'static str);

/// Stable identity of one pass supplied by a game feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GamePassId {
    pub feature: GameFeatureId,
    pub pass: &'static str,
    pub index: u32,
}

impl fmt::Display for GamePassId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.feature.0, self.pass)?;
        if self.index != 0 {
            write!(formatter, "#{}", self.index)?;
        }
        Ok(())
    }
}

/// Named frame window above which a pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameState {
    UnderOpaque,
    OverOpaque,
    OverSnapshots,
    OverTransparency,
    Final,
}

/// Stock or game pass identity used by plans and errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GraphPass {
    Stock(PassEntry),
    Game(GamePassId),
}

impl fmt::Display for GraphPass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stock(entry) => write!(formatter, "{entry}"),
            Self::Game(id) => write!(formatter, "{id}"),
        }
    }
}

/// Stock pass metadata used by the ordering graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StockNode {
    pub entry: PassEntry,
    pub pre_alpha_reflections: bool,
    pub reads: Vec<ResourceRef>,
    pub writes: Vec<ResourceRef>,
}

/// Game pass metadata in its feature's registration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameNode {
    pub id: GamePassId,
    pub prefix: bool,
    pub state: Option<FrameState>,
    pub reads: Vec<ResourceRef>,
    pub writes: Vec<ResourceRef>,
    pub over: Vec<GameFeatureId>,
}

/// Borrowed inputs and retained resources for one frame-ordering request.
#[derive(Debug)]
pub struct GraphInput<'a> {
    pub stock: &'a [StockNode],
    pub game: &'a [GameNode],
    pub color: ResourceRef,
    pub depth: ResourceRef,
    pub kept: &'a [ResourceRef],
}

/// Reason the graph cannot produce a valid frame order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphError {
    NoOrder {
        first: GraphPass,
        second: GraphPass,
    },
    OpenRead {
        reader: GraphPass,
        writer: GraphPass,
    },
    ReadBeforeWriter {
        reader: GraphPass,
        writer: GraphPass,
    },
    NoContents {
        reader: GraphPass,
        resource: ResourceRef,
    },
    Cycle(Vec<GraphPass>),
    MissingState(GamePassId),
    StateInPrefix(GamePassId),
    OrderNotMet {
        pass: GamePassId,
        feature: GameFeatureId,
    },
}

/// Returns stock passes followed by game passes in registration order. This stub never refuses an input.
pub(crate) fn order(input: &GraphInput<'_>) -> Result<Vec<GraphPass>, GraphError> {
    Ok(input
        .stock
        .iter()
        .map(|node| GraphPass::Stock(node.entry))
        .chain(input.game.iter().map(|node| GraphPass::Game(node.id)))
        .collect())
}
