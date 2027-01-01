//! The order of a frame's passes, decided from what they read and write. The game's passes are
//! shaped like Stranded's. Every case is planned with its features registered as listed and in
//! reverse, and must give the same answer.
use super::graph::{
    FrameState, GameFeatureId, GameNode, GamePassId, GraphError, GraphInput, GraphPass, StockNode,
    order,
};
use super::{PassEntry, PassSlot, ResourceRef};

mod declared_orders;
mod early_depth;
mod prefix;
mod reads;
mod stranded;

const TERRAIN: GameFeatureId = GameFeatureId("terrain");
const MESH: GameFeatureId = GameFeatureId("mesh");
const WATER: GameFeatureId = GameFeatureId("water");
const CONSTRUCTION: GameFeatureId = GameFeatureId("construction");
const REFLECTIONS: GameFeatureId = GameFeatureId("reflections");
const DECALS: GameFeatureId = GameFeatureId("decals");
const EXTRA: GameFeatureId = GameFeatureId("extra");
const A: GameFeatureId = GameFeatureId("a");
const B: GameFeatureId = GameFeatureId("b");

const COLOR: ResourceRef = ResourceRef::new("color");
const DEPTH: ResourceRef = ResourceRef::new("depth");
const SHADOWS: ResourceRef = ResourceRef::new("shadows");
const OCCLUSION: ResourceRef = ResourceRef::new("occlusion");
const SNAP_COLOR: ResourceRef = ResourceRef::new("snap.color");
const SNAP_DEPTH: ResourceRef = ResourceRef::new("snap.depth");
/// Targets of the stock deferred G-buffer pass.
const ALBEDO: ResourceRef = ResourceRef::new("albedo");
const NORMALS: ResourceRef = ResourceRef::new("normals");
/// The game's own G-buffer.
const G: [ResourceRef; 4] = [
    ResourceRef::new("g0"),
    ResourceRef::new("g1"),
    ResourceRef::new("g2"),
    ResourceRef::new("g3"),
];
const RADIANCE: ResourceRef = ResourceRef::new("radiance");
/// Targets of the short synthetic lists.
const X: ResourceRef = ResourceRef::new("x");
const OWN: ResourceRef = ResourceRef::new("own");

const CASTERS: GraphPass = stock_id(PassSlot::ShadowCasters(0));
const PREPASS: GraphPass = stock_id(PassSlot::DepthNormalPrepass);
const GBUFFER: GraphPass = stock_id(PassSlot::DeferredGbuffer);
const PYRAMID: GraphPass = stock_id(PassSlot::DepthPyramid(0));
const METADATA: GraphPass = stock_id(PassSlot::OcclusionMetadata(0));
const SSAO: GraphPass = stock_id(PassSlot::Ssao);
const SSAO_BLUR: GraphPass = stock_id(PassSlot::SsaoBlur);
const CELESTIAL: GraphPass = stock_id(PassSlot::Celestial);
const OPAQUE: GraphPass = stock_id(PassSlot::Opaque);
const CONTOUR_IDS: GraphPass = stock_id(PassSlot::ContourIds);
const COLOR_SNAPSHOT: GraphPass = stock_id(PassSlot::AfterOpaqueSnapshot);
const DEPTH_SNAPSHOT: GraphPass = stock_id(PassSlot::AfterOpaqueDepth);
const STOCK_WATER: GraphPass = stock_id(PassSlot::TransparentWater);
const ALPHA: GraphPass = stock_id(PassSlot::TransparentAlpha);
const AFTER_WATER_DEPTH: GraphPass = stock_id(PassSlot::AfterWaterDepth);
const REFLECTION_PYRAMID: GraphPass = stock_id(PassSlot::ReflectionDepthPyramid(0));
const SCREEN_SPACE: GraphPass = stock_id(PassSlot::ScreenSpaceAfterTransparent);

const fn stock_id(slot: PassSlot) -> GraphPass {
    GraphPass::Stock(PassEntry::new(slot))
}

const fn repeated(feature: GameFeatureId, pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature,
        pass,
        index,
    }
}

const fn id(feature: GameFeatureId, pass: &'static str) -> GamePassId {
    repeated(feature, pass, 0)
}

const fn game(feature: GameFeatureId, pass: &'static str) -> GraphPass {
    GraphPass::Game(id(feature, pass))
}

fn stock_pass(slot: PassSlot, reads: &[ResourceRef], writes: &[ResourceRef]) -> StockNode {
    StockNode {
        entry: PassEntry::new(slot),
        pre_alpha_reflections: false,
        reads: reads.to_vec(),
        writes: writes.to_vec(),
    }
}

fn stock() -> Vec<StockNode> {
    vec![
        stock_pass(PassSlot::ShadowCasters(0), &[], &[SHADOWS]),
        stock_pass(PassSlot::DepthNormalPrepass, &[], &[DEPTH]),
        stock_pass(PassSlot::DepthPyramid(0), &[DEPTH], &[]),
        stock_pass(PassSlot::OcclusionMetadata(0), &[], &[]),
        stock_pass(PassSlot::Ssao, &[], &[]),
        stock_pass(PassSlot::SsaoBlur, &[], &[OCCLUSION]),
        stock_pass(PassSlot::Celestial, &[], &[]),
        stock_pass(PassSlot::Opaque, &[], &[COLOR, DEPTH]),
        stock_pass(PassSlot::ContourIds, &[], &[]),
        stock_pass(PassSlot::AfterOpaqueSnapshot, &[COLOR], &[SNAP_COLOR]),
        stock_pass(PassSlot::AfterOpaqueDepth, &[DEPTH], &[SNAP_DEPTH]),
        stock_pass(PassSlot::TransparentWater, &[], &[COLOR, DEPTH]),
        stock_pass(PassSlot::TransparentAlpha, &[], &[COLOR]),
        stock_pass(PassSlot::AfterWaterDepth, &[], &[]),
        stock_pass(PassSlot::ReflectionDepthPyramid(0), &[], &[]),
        stock_pass(PassSlot::ScreenSpaceAfterTransparent, &[], &[]),
    ]
}

fn in_stock_order(mut stock: Vec<StockNode>) -> Vec<StockNode> {
    stock.sort_by_key(|node| node.entry.slot().forward_order(node.pre_alpha_reflections));
    stock
}

fn stock_without_casters() -> Vec<StockNode> {
    let mut stock = stock();
    stock.retain(|node| node.entry.slot() != PassSlot::ShadowCasters(0));
    stock
}

fn stock_with_deferred_gbuffer() -> Vec<StockNode> {
    let mut stock = stock();
    stock.push(stock_pass(
        PassSlot::DeferredGbuffer,
        &[],
        &[ALBEDO, NORMALS, DEPTH],
    ));
    in_stock_order(stock)
}

fn stock_with_pre_alpha_reflections() -> Vec<StockNode> {
    let mut stock = stock();
    for node in &mut stock {
        node.pre_alpha_reflections = node.entry.slot() == PassSlot::ReflectionDepthPyramid(0);
    }
    in_stock_order(stock)
}

fn pass(id: GamePassId) -> GameNode {
    GameNode {
        id,
        prefix: false,
        over_stock_gbuffer: false,
        state: None,
        reads: Vec::new(),
        writes: Vec::new(),
        over: Vec::new(),
    }
}

fn prefix_pass(id: GamePassId) -> GameNode {
    GameNode {
        prefix: true,
        ..pass(id)
    }
}

impl GameNode {
    fn at(mut self, state: FrameState) -> Self {
        self.state = Some(state);
        self
    }

    fn reading(mut self, resources: &[ResourceRef]) -> Self {
        self.reads.extend_from_slice(resources);
        self
    }

    fn writing(mut self, resources: &[ResourceRef]) -> Self {
        self.writes.extend_from_slice(resources);
        self
    }

    fn over_stock_gbuffer(mut self) -> Self {
        self.over_stock_gbuffer = true;
        self
    }

    fn drawn_over(mut self, features: &[GameFeatureId]) -> Self {
        self.over.extend_from_slice(features);
        self
    }
}

fn terrain() -> Vec<GameNode> {
    let [normal, mip, index] =
        ["terrain.normal", "terrain.mip", "terrain.index"].map(ResourceRef::new);
    let [mask0, mask1, mask2] = ["mask0", "mask1", "mask2"].map(ResourceRef::new);
    let page = |layer| ResourceRef {
        layer,
        ..ResourceRef::new("terrain.pages")
    };
    let mut passes = vec![
        prefix_pass(id(TERRAIN, "normal")).writing(&[normal]),
        prefix_pass(id(TERRAIN, "mip"))
            .reading(&[normal])
            .writing(&[mip]),
        prefix_pass(id(TERRAIN, "fill")).writing(&[index]),
    ];
    for layer in 1..=2 {
        passes.extend([
            prefix_pass(repeated(TERRAIN, "masks_a", layer)).writing(&[mask0, mask1]),
            prefix_pass(repeated(TERRAIN, "masks_b", layer)).writing(&[mask2]),
            prefix_pass(repeated(TERRAIN, "splat", layer))
                .reading(&[mask0, mask1, mask2])
                .writing(&[page(layer)]),
        ]);
    }
    passes.push(
        prefix_pass(id(TERRAIN, "draw"))
            .reading(&[index, normal, mip, page(1), page(2)])
            .writing(&G)
            .writing(&[DEPTH]),
    );
    passes
}

fn mesh() -> Vec<GameNode> {
    let lit = ResourceRef::new("lit");
    vec![
        prefix_pass(id(MESH, "mesh"))
            .writing(&G)
            .writing(&[DEPTH])
            .drawn_over(&[TERRAIN, DECALS]),
        prefix_pass(id(MESH, "products"))
            .reading(&G)
            .writing(&[ResourceRef::new("mesh.normals")]),
        pass(id(MESH, "light"))
            .at(FrameState::UnderOpaque)
            .reading(&G)
            .reading(&[DEPTH, OCCLUSION, SHADOWS])
            .writing(&[lit]),
        pass(id(MESH, "composite"))
            .at(FrameState::UnderOpaque)
            .reading(&[lit, G[2], G[3]])
            .writing(&[COLOR]),
    ]
}

fn water() -> Vec<GameNode> {
    let copy = ResourceRef::new("water.scene");
    vec![
        pass(id(WATER, "scene"))
            .reading(&[SNAP_COLOR])
            .writing(&[copy]),
        pass(id(WATER, "water"))
            .at(FrameState::OverSnapshots)
            .reading(&[copy, SNAP_DEPTH])
            .writing(&G)
            .writing(&[DEPTH, COLOR]),
    ]
}

fn construction() -> Vec<GameNode> {
    vec![
        pass(id(CONSTRUCTION, "construction"))
            .at(FrameState::OverSnapshots)
            .reading(&[SNAP_DEPTH])
            .writing(&G)
            .writing(&[DEPTH, COLOR])
            .drawn_over(&[WATER]),
    ]
}

fn reflections() -> Vec<GameNode> {
    let delta = ResourceRef::new("reflections.delta");
    vec![
        pass(id(REFLECTIONS, "kernels"))
            .at(FrameState::OverTransparency)
            .reading(&[G[0], G[2], G[3], SNAP_COLOR])
            .writing(&[RADIANCE]),
        pass(id(REFLECTIONS, "apply"))
            .reading(&[RADIANCE])
            .reading(&G)
            .writing(&[delta]),
        pass(id(REFLECTIONS, "composite"))
            .at(FrameState::OverTransparency)
            .reading(&[delta, G[2], G[3]])
            .writing(&[COLOR]),
    ]
}

/// Stranded's features, each with its passes in listed order.
fn stranded() -> Vec<Vec<GameNode>> {
    vec![terrain(), mesh(), water(), construction(), reflections()]
}

fn stranded_with(feature: Vec<GameNode>) -> Vec<Vec<GameNode>> {
    let mut features = stranded();
    features.push(feature);
    features
}

/// Saved decals: they blend into three G-buffer targets, and read the fourth and the depth.
fn decals() -> Vec<GameNode> {
    vec![
        prefix_pass(id(DECALS, "decals"))
            .reading(&[G[3], DEPTH])
            .writing(&G[..3])
            .drawn_over(&[TERRAIN]),
    ]
}

fn without(mut features: Vec<Vec<GameNode>>, gone: GameFeatureId) -> Vec<Vec<GameNode>> {
    features.retain(|passes| passes.iter().all(|node| node.id.feature != gone));
    features
}

fn without_pass(mut features: Vec<Vec<GameNode>>, gone: GamePassId) -> Vec<Vec<GameNode>> {
    for passes in &mut features {
        passes.retain(|node| node.id != gone);
    }
    features
}

fn edited(
    mut features: Vec<Vec<GameNode>>,
    id: GamePassId,
    change: impl FnOnce(&mut GameNode),
) -> Vec<Vec<GameNode>> {
    let node = features
        .iter_mut()
        .flatten()
        .find(|node| node.id == id)
        .expect("the list holds the edited pass");
    change(node);
    features
}

/// Stranded's list with the terrain draw of one index bank.
fn with_bank(bank: u32) -> Vec<Vec<GameNode>> {
    edited(stranded(), id(TERRAIN, "draw"), |draw| draw.id.index = bank)
}

/// The plan with the features registered as listed, then in reverse. The passes inside a feature
/// keep their order.
fn plans(
    stock: &[StockNode],
    features: &[Vec<GameNode>],
    kept: &[ResourceRef],
) -> [(&'static str, Result<Vec<GraphPass>, GraphError>); 2] {
    let reversed: Vec<GameNode> = features.iter().rev().flatten().cloned().collect();
    [
        ("registered as listed", features.concat()),
        ("registered in reverse", reversed),
    ]
    .map(|(registered, game)| {
        let input = GraphInput {
            stock,
            game: &game,
            color: Some(COLOR),
            depth: Some(DEPTH),
            kept,
        };
        (registered, order(&input))
    })
}

#[track_caller]
fn assert_order_keeping(
    stock: &[StockNode],
    features: &[Vec<GameNode>],
    kept: &[ResourceRef],
    chain: &[GraphPass],
) {
    for (registered, plan) in plans(stock, features, kept) {
        let plan = plan.expect(registered);
        let placed: Vec<_> = plan
            .iter()
            .copied()
            .filter(|pass| chain.contains(pass))
            .collect();
        assert_eq!(placed, chain, "{registered}");
        let count = stock.len() + features.iter().map(Vec::len).sum::<usize>();
        assert_eq!(plan.len(), count, "{registered}");
    }
}

/// The passes of `chain` run in that order, and the plan holds as many passes as the input.
#[track_caller]
fn assert_order(stock: &[StockNode], features: &[Vec<GameNode>], chain: &[GraphPass]) {
    assert_order_keeping(stock, features, &[], chain);
}

#[track_caller]
fn assert_refused_keeping(
    stock: &[StockNode],
    features: &[Vec<GameNode>],
    kept: &[ResourceRef],
    error: &GraphError,
) {
    for (registered, plan) in plans(stock, features, kept) {
        assert_eq!(plan.as_ref(), Err(error), "{registered}");
    }
}

#[track_caller]
fn assert_refused(stock: &[StockNode], features: &[Vec<GameNode>], error: &GraphError) {
    assert_refused_keeping(stock, features, &[], error);
}

/// Refused with one cycle that holds every pass of `members`.
#[track_caller]
fn assert_cycle(features: &[Vec<GameNode>], members: &[GraphPass]) {
    for (registered, plan) in plans(&stock(), features, &[]) {
        let Err(GraphError::Cycle(passes)) = plan else {
            panic!("{registered}: expected a cycle, got {plan:?}");
        };
        for member in members {
            assert!(
                passes.contains(member),
                "{registered}: {member} is not in {passes:?}"
            );
        }
    }
}
