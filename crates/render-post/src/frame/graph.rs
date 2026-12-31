use super::{PassEntry, PassSlot, ResourceRef};
use std::fmt;

/// Stable identity of a game feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GameFeatureId(pub &'static str);

impl GameFeatureId {
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }
}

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// Draws over what the stock G-buffer pass drew. A prefix pass that neither declares this nor
    /// follows that pass through a read runs before it, and that pass loads what it wrote.
    pub over_stock_gbuffer: bool,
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
    /// The frame colour attachment, if the frame has one.
    pub color: Option<ResourceRef>,
    /// The frame depth attachment, if the frame has one.
    pub depth: Option<ResourceRef>,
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
    InvalidStockSlot(PassEntry),
    OrderNotMet {
        pass: GamePassId,
        feature: GameFeatureId,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOrder { first, second } => {
                write!(formatter, "unordered writers {first} and {second}")
            }
            Self::OpenRead { reader, writer } => write!(
                formatter,
                "read by {reader} is unordered with writer {writer}"
            ),
            Self::ReadBeforeWriter { reader, writer } => {
                write!(formatter, "{reader} reads before writer {writer}")
            }
            Self::NoContents { reader, resource } => {
                write!(formatter, "{reader} reads unavailable {resource:?}")
            }
            Self::Cycle(passes) => write!(formatter, "cycle among {passes:?}"),
            Self::MissingState(pass) => write!(formatter, "{pass} has no required state"),
            Self::StateInPrefix(pass) => write!(formatter, "prefix pass {pass} declares a state"),
            Self::InvalidStockSlot(entry) => write!(formatter, "stock node has game slot {entry}"),
            Self::OrderNotMet { pass, feature } => {
                write!(formatter, "{pass} does not follow feature {}", feature.0)
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// Plans stock and game passes from their placement constraints and resource dependencies.
///
/// # Errors
/// Returns the first graph refusal, naming the affected passes.
pub fn order(input: &GraphInput<'_>) -> Result<Vec<GraphPass>, GraphError> {
    validate_stock_slots(input)?;
    let count = input.stock.len() + input.game.len();
    let mut edges = vec![vec![false; count]; count];
    add_stock_order(&mut edges, input.stock.len());
    validate_states(input)?;
    add_state_edges(&mut edges, input);
    add_window_edges(&mut edges, input);
    add_feature_edges(&mut edges, input);
    add_declared_edges(&mut edges, input);
    add_prefix_window_edges(&mut edges, input);
    add_declared_gbuffer_edges(&mut edges, input);
    let (reads, writers) = collect_reads(input);
    let initial_reach = reachability(&edges);
    let rejected_single = rejected_single_writer_reads(input, &reads, &writers, &initial_reach);
    add_single_writer_edges(&mut edges, &reads, &writers, &initial_reach);
    add_gbuffer_side_edges(&mut edges, input);

    let reach = reachability(&edges);
    check_writer_order(input, &reach)?;
    check_contents(input, &reads, &writers)?;
    check_open_reads(input, &reads, &writers, &reach)?;
    check_reads_before_writers(input, &reads, &writers, &reach, &rejected_single)?;
    if let Some(cycle) = find_cycle(&reach, input) {
        return Err(GraphError::Cycle(cycle));
    }
    check_declared_orders(input, &reach)?;
    topological_order(input, &edges, &reach)
}

fn validate_states(input: &GraphInput<'_>) -> Result<(), GraphError> {
    let mut game: Vec<_> = input.game.iter().collect();
    game.sort_by_key(|node| node.id);
    for node in game {
        if node.prefix && node.state.is_some() {
            return Err(GraphError::StateInPrefix(node.id));
        }
    }
    let mut missing: Vec<_> = input
        .game
        .iter()
        .filter(|node| {
            !node.prefix
                && node.state.is_none()
                && node.writes.iter().any(|write| {
                    input
                        .color
                        .is_some_and(|color| same_resource(*write, color))
                        || input
                            .depth
                            .is_some_and(|depth| same_resource(*write, depth))
                })
        })
        .map(|node| node.id)
        .collect();
    missing.sort();
    if let Some(id) = missing.first() {
        return Err(GraphError::MissingState(*id));
    }
    Ok(())
}

fn add_stock_order(edges: &mut [Vec<bool>], stock_count: usize) {
    for (index, row) in edges
        .iter_mut()
        .enumerate()
        .take(stock_count.saturating_sub(1))
    {
        row[index + 1] = true;
    }
}

fn validate_stock_slots(input: &GraphInput<'_>) -> Result<(), GraphError> {
    match input
        .stock
        .iter()
        .find(|node| matches!(node.entry.slot(), PassSlot::Game(_)))
    {
        Some(node) => Err(GraphError::InvalidStockSlot(node.entry)),
        None => Ok(()),
    }
}

fn slot_key(node: &StockNode) -> (u8, u32, u32) {
    node.entry
        .slot()
        .forward_order(node.pre_alpha_reflections)
        .expect("stock nodes have a stock position")
}

fn state_key(state: FrameState) -> (u8, u32) {
    match state {
        FrameState::UnderOpaque => (8, 0),
        FrameState::OverOpaque => (10, 0),
        FrameState::OverSnapshots => (12, 1),
        FrameState::OverTransparency => (17, 0),
        FrameState::Final => (22, 0),
    }
}

fn add_state_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    for (game_index, node) in input.game.iter().enumerate() {
        let Some(state) = node.state else { continue };
        let key = state_key(state);
        let index = input.stock.len() + game_index;
        for (stock_index, stock) in input.stock.iter().enumerate() {
            let stock_key = slot_key(stock);
            if (stock_key.0, stock_key.1) < key {
                edges[stock_index][index] = true;
            } else if (stock_key.0, stock_key.1) > key {
                edges[index][stock_index] = true;
            }
        }
    }
}

/// Orders game passes of different windows directly. A frame may list no stock pass between two
/// windows, and then the edges to the stock passes leave them unordered.
fn add_window_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    let windows: Vec<_> = input.game.iter().map(window_key).collect();
    for (first, earlier) in windows.iter().enumerate() {
        for (second, later) in windows.iter().enumerate() {
            if let (Some(earlier), Some(later)) = (earlier, later)
                && earlier < later
            {
                edges[input.stock.len() + first][input.stock.len() + second] = true;
            }
        }
    }
}

/// Where the window of a game pass starts. A pass with neither a prefix role nor a state has none.
fn window_key(node: &GameNode) -> Option<(u8, u32)> {
    if node.prefix {
        PassSlot::DepthNormalPrepass.forward_position()
    } else {
        node.state.map(state_key)
    }
}

/// The prefix passes with their positions in the graph.
fn prefix_passes<'a>(input: &'a GraphInput<'_>) -> impl Iterator<Item = (usize, &'a GameNode)> {
    input
        .game
        .iter()
        .enumerate()
        .filter(|(_, node)| node.prefix)
        .map(move |(index, node)| (input.stock.len() + index, node))
}

fn add_prefix_window_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    let prepass_key = PassSlot::DepthNormalPrepass
        .forward_order(false)
        .expect("stock pass has forward order");
    let gbuffer_key = PassSlot::DeferredGbuffer
        .forward_order(false)
        .expect("stock pass has forward order");
    for (index, _) in prefix_passes(input) {
        for (stock_index, stock) in input.stock.iter().enumerate() {
            let key = slot_key(stock);
            if key <= prepass_key {
                edges[stock_index][index] = true;
            } else if key > gbuffer_key {
                edges[index][stock_index] = true;
            }
        }
    }
}

fn gbuffer_index(input: &GraphInput<'_>) -> Option<usize> {
    input
        .stock
        .iter()
        .position(|node| node.entry.slot() == PassSlot::DeferredGbuffer)
}

/// Puts the passes declared over the stock G-buffer pass after it.
fn add_declared_gbuffer_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    let Some(gbuffer) = gbuffer_index(input) else {
        return;
    };
    for (index, node) in input.game.iter().enumerate() {
        if node.over_stock_gbuffer {
            edges[gbuffer][input.stock.len() + index] = true;
        }
    }
}

/// Puts every prefix pass that nothing places after the stock G-buffer pass before it. Runs once
/// the reads with one writer have their edges, because they can place a pass after it too.
fn add_gbuffer_side_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    let Some(gbuffer) = gbuffer_index(input) else {
        return;
    };
    let reach = reachability(edges);
    for (index, _) in prefix_passes(input) {
        if !reach[gbuffer][index] {
            edges[index][gbuffer] = true;
        }
    }
}

fn add_feature_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    for (first, a) in input.game.iter().enumerate() {
        for (second, b) in input.game.iter().enumerate().skip(first + 1) {
            if a.id.feature == b.id.feature && touches(&a.reads, &a.writes, &b.reads, &b.writes) {
                edges[input.stock.len() + first][input.stock.len() + second] = true;
            }
        }
    }
}

fn add_declared_edges(edges: &mut [Vec<bool>], input: &GraphInput<'_>) {
    for (index, node) in input.game.iter().enumerate() {
        for (earlier_index, earlier) in input.game.iter().enumerate().filter(|(_, other)| {
            other.id.feature != node.id.feature && node.over.contains(&other.id.feature)
        }) {
            if declared_relevant(node, earlier, input) && !redraws_later(node, earlier, input) {
                edges[input.stock.len() + earlier_index][input.stock.len() + index] = true;
            }
        }
    }
}

/// Whether `named` only writes again, in a later window than `node`, what its feature can write
/// before `node`. The declared order then holds through the earlier writers, and an edge from
/// `named` would contradict the states.
fn redraws_later(node: &GameNode, named: &GameNode, input: &GraphInput<'_>) -> bool {
    let Some(window) = window_key(node) else {
        return false;
    };
    let later = |other: &GameNode| window_key(other).is_some_and(|key| key > window);
    let drawn_before = |resource: ResourceRef| {
        input.game.iter().any(|other| {
            other.id.feature == named.id.feature
                && !later(other)
                && writes_overlap(&other.writes, &[resource])
        })
    };
    later(named)
        && named
            .writes
            .iter()
            .filter(|write| writes_overlap(&node.writes, &[**write]))
            .all(|write| drawn_before(*write))
}

fn declared_relevant(node: &GameNode, named: &GameNode, input: &GraphInput<'_>) -> bool {
    let same_window = (node.prefix && named.prefix)
        || (!node.prefix && !named.prefix && node.state.is_some() && node.state == named.state);
    writers_conflict(node, named, input)
        || (same_window && touches(&node.reads, &node.writes, &named.reads, &named.writes))
}

fn same_resource(a: ResourceRef, b: ResourceRef) -> bool {
    a.name == b.name && a.layer == b.layer && a.mip == b.mip
}

fn touches(
    a_reads: &[ResourceRef],
    a_writes: &[ResourceRef],
    b_reads: &[ResourceRef],
    b_writes: &[ResourceRef],
) -> bool {
    a_writes.iter().any(|a| {
        b_writes
            .iter()
            .chain(b_reads)
            .any(|b| same_resource(*a, *b))
    }) || a_reads
        .iter()
        .any(|a| b_writes.iter().any(|b| same_resource(*a, *b)))
}

fn reachability(edges: &[Vec<bool>]) -> Vec<Vec<bool>> {
    let mut reachable = edges.to_vec();
    for (middle, _) in edges.iter().enumerate() {
        let middle_row = reachable[middle].clone();
        for row in &mut reachable {
            if row[middle] {
                for (to, path) in middle_row.iter().enumerate() {
                    row[to] |= path;
                }
            }
        }
    }
    reachable
}

type ReadEntry = (usize, ResourceRef);
fn collect_reads(input: &GraphInput<'_>) -> (Vec<ReadEntry>, Vec<(ResourceRef, usize)>) {
    let mut reads = Vec::new();
    let mut writers = Vec::new();
    for (i, node) in input.stock.iter().enumerate() {
        reads.extend(node.reads.iter().copied().map(|r| (i, r)));
        writers.extend(node.writes.iter().copied().map(|r| (r, i)));
    }
    for (i, node) in input.game.iter().enumerate() {
        let index = input.stock.len() + i;
        reads.extend(node.reads.iter().copied().map(|r| (index, r)));
        writers.extend(node.writes.iter().copied().map(|r| (r, index)));
    }
    reads.sort_by_key(|(i, r)| (graph_pass_at(input, *i), *r));
    writers.sort_by_key(|(r, i)| (*r, *i));
    (reads, writers)
}

fn writers_for(resource: ResourceRef, writers: &[(ResourceRef, usize)]) -> Vec<usize> {
    let mut result: Vec<_> = writers
        .iter()
        .filter_map(|(written, index)| same_resource(resource, *written).then_some(*index))
        .collect();
    result.sort_unstable();
    result.dedup();
    result
}

fn check_contents(
    input: &GraphInput<'_>,
    reads: &[ReadEntry],
    writers: &[(ResourceRef, usize)],
) -> Result<(), GraphError> {
    let mut missing = Vec::new();
    for (reader, resource) in reads {
        if writers_for(*resource, writers).is_empty()
            && !input
                .kept
                .iter()
                .any(|kept| same_resource(*resource, *kept))
        {
            missing.push((*reader, *resource));
        }
    }
    missing.sort_by_key(|(reader, resource)| (graph_pass_at(input, *reader), *resource));
    if let Some((reader, resource)) = missing.first() {
        return Err(GraphError::NoContents {
            reader: graph_pass_at(input, *reader),
            resource: *resource,
        });
    }
    Ok(())
}

fn check_open_reads(
    input: &GraphInput<'_>,
    reads: &[ReadEntry],
    writers: &[(ResourceRef, usize)],
    reach: &[Vec<bool>],
) -> Result<(), GraphError> {
    let mut open = Vec::new();
    for (reader, resource) in reads {
        let candidates = writers_for(*resource, writers);
        if candidates.len() < 2 {
            continue;
        }
        for writer in candidates {
            if writer != *reader && !reach[*reader][writer] && !reach[writer][*reader] {
                open.push((*reader, writer));
            }
        }
    }
    open.sort_by_key(|(reader, writer)| {
        (graph_pass_at(input, *reader), graph_pass_at(input, *writer))
    });
    if let Some((reader, writer)) = open.first() {
        return Err(GraphError::OpenRead {
            reader: graph_pass_at(input, *reader),
            writer: graph_pass_at(input, *writer),
        });
    }
    Ok(())
}

/// Refuses a read that every writer comes after. A reader that a writer also reaches is in a
/// cycle, which is reported as one. Reads with one writer were decided before their own edges
/// were added, and arrive in `rejected_single`.
fn check_reads_before_writers(
    input: &GraphInput<'_>,
    reads: &[ReadEntry],
    writers: &[(ResourceRef, usize)],
    reach: &[Vec<bool>],
    rejected_single: &[(usize, usize)],
) -> Result<(), GraphError> {
    let mut failures = rejected_single.to_vec();
    for (reader, resource) in reads {
        let candidates = writers_for(*resource, writers);
        if candidates.len() > 1
            && candidates.iter().all(|writer| !reach[*writer][*reader])
            && !kept_feature_read(input, *reader, *resource, &candidates)
        {
            failures.extend(
                candidates
                    .into_iter()
                    .filter(|writer| writer != reader)
                    .map(|writer| (*reader, writer)),
            );
        }
    }
    failures.sort_by_key(|(reader, writer)| {
        (graph_pass_at(input, *reader), graph_pass_at(input, *writer))
    });
    if let Some((reader, writer)) = failures.first() {
        return Err(GraphError::ReadBeforeWriter {
            reader: graph_pass_at(input, *reader),
            writer: graph_pass_at(input, *writer),
        });
    }
    Ok(())
}

/// Whether the read gets contents kept from an earlier frame because only its own feature, whose
/// listed order governs, writes the resource in this one.
fn kept_feature_read(
    input: &GraphInput<'_>,
    reader: usize,
    resource: ResourceRef,
    writers: &[usize],
) -> bool {
    if !input.kept.iter().any(|kept| same_resource(resource, *kept)) {
        return false;
    }
    let Some(reader_node) = reader
        .checked_sub(input.stock.len())
        .and_then(|index| input.game.get(index))
    else {
        return false;
    };
    writers.iter().all(|writer| {
        *writer >= input.stock.len()
            && input.game[*writer - input.stock.len()].id.feature == reader_node.id.feature
    })
}

fn graph_pass_at(input: &GraphInput<'_>, index: usize) -> GraphPass {
    if index < input.stock.len() {
        GraphPass::Stock(input.stock[index].entry)
    } else {
        GraphPass::Game(input.game[index - input.stock.len()].id)
    }
}

fn check_writer_order(input: &GraphInput<'_>, reach: &[Vec<bool>]) -> Result<(), GraphError> {
    let mut conflicts = Vec::new();
    for (game_index, game) in input.game.iter().enumerate() {
        let game_node = input.stock.len() + game_index;
        for (stock_index, stock) in input.stock.iter().enumerate() {
            if writes_overlap(&game.writes, &stock.writes)
                && !ordered_pair(reach, stock_index, game_node)
            {
                conflicts.push(sorted_pair(
                    graph_pass_at(input, stock_index),
                    graph_pass_at(input, game_node),
                ));
            }
        }
        for (other_index, other) in input.game.iter().enumerate().skip(game_index + 1) {
            if game.id.feature != other.id.feature
                && writers_conflict(game, other, input)
                && !ordered_pair(reach, game_node, input.stock.len() + other_index)
            {
                conflicts.push(sorted_pair(
                    graph_pass_at(input, game_node),
                    graph_pass_at(input, input.stock.len() + other_index),
                ));
            }
        }
    }
    conflicts.sort();
    if let Some((first, second)) = conflicts.first() {
        return Err(GraphError::NoOrder {
            first: *first,
            second: *second,
        });
    }
    Ok(())
}

fn writes_overlap(first: &[ResourceRef], second: &[ResourceRef]) -> bool {
    first
        .iter()
        .any(|a| second.iter().any(|b| same_resource(*a, *b)))
}

fn writers_conflict(first: &GameNode, second: &GameNode, input: &GraphInput<'_>) -> bool {
    writes_overlap(&first.writes, &second.writes)
        || (first.state.is_some()
            && first.state == second.state
            && writes_frame(first, input)
            && writes_frame(second, input))
}

fn ordered_pair(reach: &[Vec<bool>], first: usize, second: usize) -> bool {
    reach[first][second] || reach[second][first]
}

fn sorted_pair(first: GraphPass, second: GraphPass) -> (GraphPass, GraphPass) {
    if first <= second {
        (first, second)
    } else {
        (second, first)
    }
}

fn writes_frame(node: &GameNode, input: &GraphInput<'_>) -> bool {
    node.writes.iter().any(|r| {
        input.color.is_some_and(|color| same_resource(*r, color))
            || input.depth.is_some_and(|depth| same_resource(*r, depth))
    })
}

fn add_single_writer_edges(
    edges: &mut [Vec<bool>],
    reads: &[ReadEntry],
    writers: &[(ResourceRef, usize)],
    reach: &[Vec<bool>],
) {
    for (reader, resource) in reads {
        let candidates = writers_for(*resource, writers);
        if candidates.len() == 1 {
            let writer = candidates[0];
            if writer != *reader && !reach[*reader][writer] && !reach[writer][*reader] {
                edges[writer][*reader] = true;
            }
        }
    }
}

/// Reports only the strongly connected set containing the smallest cyclic pass.
fn find_cycle(reach: &[Vec<bool>], input: &GraphInput<'_>) -> Option<Vec<GraphPass>> {
    let smallest = reach
        .iter()
        .enumerate()
        .filter(|(index, row)| row[*index])
        .map(|(index, _)| index)
        .min_by_key(|index| graph_pass_at(input, *index))?;
    let mut component: Vec<_> = reach
        .iter()
        .enumerate()
        .filter(|(index, _)| reach[smallest][*index] && reach[*index][smallest])
        .map(|(index, _)| graph_pass_at(input, index))
        .collect();
    component.sort();
    Some(component)
}

/// Reads whose only writer the edges so far already place after the reader. Their own edge would
/// close a cycle that names other passes, so it is left out and the read is refused by name.
fn rejected_single_writer_reads(
    input: &GraphInput<'_>,
    reads: &[ReadEntry],
    writers: &[(ResourceRef, usize)],
    reach: &[Vec<bool>],
) -> Vec<(usize, usize)> {
    let mut rejected = Vec::new();
    for (reader, resource) in reads {
        let candidates = writers_for(*resource, writers);
        if let [writer] = candidates.as_slice()
            && writer != reader
            && reach[*reader][*writer]
            && !reach[*writer][*reader]
            && !kept_feature_read(input, *reader, *resource, &candidates)
        {
            rejected.push((*reader, *writer));
        }
    }
    rejected
}

fn check_declared_orders(input: &GraphInput<'_>, reach: &[Vec<bool>]) -> Result<(), GraphError> {
    let mut failures = Vec::new();
    for (index, node) in input.game.iter().enumerate() {
        let pass_index = input.stock.len() + index;
        for feature in &node.over {
            if *feature == node.id.feature {
                continue;
            }
            if !declared_resources_met(input, node, *feature, pass_index, reach) {
                failures.push((node.id, *feature));
            }
        }
    }
    failures.sort();
    if let Some((pass, feature)) = failures.first() {
        return Err(GraphError::OrderNotMet {
            pass: *pass,
            feature: *feature,
        });
    }
    Ok(())
}

fn declared_resources_met(
    input: &GraphInput<'_>,
    node: &GameNode,
    feature: GameFeatureId,
    pass_index: usize,
    reach: &[Vec<bool>],
) -> bool {
    let touched = node.reads.iter().chain(&node.writes);
    for resource in touched {
        let writers: Vec<_> = input
            .game
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.id.feature == feature
                    && candidate
                        .writes
                        .iter()
                        .any(|write| same_resource(*write, *resource))
            })
            .map(|(index, _)| input.stock.len() + index)
            .collect();
        if !writers.is_empty() && writers.iter().all(|writer| !reach[*writer][pass_index]) {
            return false;
        }
    }
    true
}

/// Fills the frame from its end, so each game pass runs as late as its edges allow. Game passes
/// that no edge separates keep their registration order.
fn topological_order(
    input: &GraphInput<'_>,
    edges: &[Vec<bool>],
    reach: &[Vec<bool>],
) -> Result<Vec<GraphPass>, GraphError> {
    let mut remaining = vec![true; edges.len()];
    let mut reverse_order = Vec::with_capacity(edges.len());
    while reverse_order.len() < edges.len() {
        // Game passes have the highest positions, so the last free pass is a game pass if any is.
        let last_free = edges.iter().enumerate().rposition(|(node, after)| {
            remaining[node]
                && !after
                    .iter()
                    .zip(&remaining)
                    .any(|(edge, left)| *edge && *left)
        });
        let Some(node) = last_free else {
            return Err(GraphError::Cycle(
                find_cycle(reach, input).unwrap_or_default(),
            ));
        };
        remaining[node] = false;
        reverse_order.push(graph_pass_at(input, node));
    }
    reverse_order.reverse();
    Ok(reverse_order)
}
