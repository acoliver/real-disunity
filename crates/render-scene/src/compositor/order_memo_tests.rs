use super::OrderMemo;
use worldrunner_render_post::{
    FrameState, GameFeatureId, GameNode, GamePassId, GraphInput, GraphPass, PassEntry, PassSlot,
    ResourceRef, StockNode, order,
};

const COLOR: ResourceRef = ResourceRef::new("scene color");
const DEPTH: ResourceRef = ResourceRef::new("scene depth");
const OTHER: ResourceRef = ResourceRef::new("other");

#[derive(Clone)]
struct Input {
    stock: Vec<StockNode>,
    game: Vec<GameNode>,
    color: Option<ResourceRef>,
    depth: Option<ResourceRef>,
    kept: Vec<ResourceRef>,
}

impl Input {
    fn graph(&self) -> GraphInput<'_> {
        GraphInput {
            stock: &self.stock,
            game: &self.game,
            color: self.color,
            depth: self.depth,
            kept: &self.kept,
        }
    }
}

const fn id(feature: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: GameFeatureId::new(feature),
        pass: "pass",
        index,
    }
}

fn game(id: GamePassId, write: ResourceRef) -> GameNode {
    GameNode {
        id,
        prefix: false,
        over_stock_gbuffer: false,
        state: Some(FrameState::OverOpaque),
        reads: Vec::new(),
        writes: vec![write],
        over: Vec::new(),
    }
}

/// A frame whose two game passes write different targets.
fn input() -> Input {
    Input {
        stock: vec![StockNode {
            entry: PassEntry::new(PassSlot::Opaque),
            pre_alpha_reflections: false,
            reads: Vec::new(),
            writes: vec![COLOR, DEPTH],
        }],
        game: vec![
            game(id("first", 0), ResourceRef::new("first target")),
            game(id("second", 0), ResourceRef::new("second target")),
        ],
        color: Some(COLOR),
        depth: Some(DEPTH),
        kept: Vec::new(),
    }
}

/// A frame that differs from the others only in the index of its first game pass.
fn numbered(index: u32) -> Input {
    let mut input = input();
    input.game[0].id.index = index;
    input
}

#[test]
fn an_equal_input_is_ordered_once() {
    let mut memo = OrderMemo::default();
    let expected = order(&input().graph()).unwrap();
    for _ in 0..3 {
        // A new input each time: equality decides, not the address.
        assert_eq!(memo.order(&input().graph()).unwrap(), expected);
    }
    assert_eq!(memo.computed(), 1);
}

/// A named edit of one part of the input.
type Edit = (&'static str, fn(&mut Input));

#[test]
fn a_change_to_any_part_of_the_input_is_ordered_again() {
    let edits: [Edit; 15] = [
        ("stock entry", |input| {
            input.stock[0].entry = PassEntry::new(PassSlot::DepthNormalPrepass);
        }),
        ("early reflections", |input| {
            input.stock[0].pre_alpha_reflections = true;
        }),
        ("stock reads", |input| input.stock[0].reads.push(OTHER)),
        ("stock writes", |input| input.stock[0].writes.push(OTHER)),
        ("game id", |input| input.game[0].id.index = 1),
        ("prefix", |input| input.game[0].prefix = true),
        ("over the stock G-buffer", |input| {
            input.game[0].over_stock_gbuffer = true;
        }),
        ("state", |input| {
            input.game[0].state = Some(FrameState::Final);
        }),
        ("game reads", |input| input.game[0].reads.push(COLOR)),
        ("game writes", |input| input.game[0].writes.push(OTHER)),
        ("over", |input| {
            input.game[0].over.push(GameFeatureId::new("second"));
        }),
        ("listed order", |input| input.game.swap(0, 1)),
        ("colour", |input| input.color = None),
        ("depth", |input| input.depth = None),
        ("kept", |input| input.kept.push(OTHER)),
    ];
    for (what, edit) in edits {
        let mut memo = OrderMemo::default();
        memo.order(&input().graph()).unwrap();
        let mut changed = input();
        edit(&mut changed);
        let remembered = memo.order(&changed.graph()).map(<[GraphPass]>::to_vec);
        assert_eq!(remembered, order(&changed.graph()), "{what}");
        assert_eq!(memo.computed(), 2, "{what} must be ordered again");
    }
}

#[test]
fn a_refusal_is_not_remembered_and_keeps_the_orders_before_it() {
    let mut memo = OrderMemo::default();
    memo.order(&input().graph()).unwrap();
    let mut refused = input();
    refused.game[0].reads.push(OTHER);
    let expected = order(&refused.graph()).unwrap_err();
    for _ in 0..2 {
        assert_eq!(memo.order(&refused.graph()).unwrap_err(), expected);
    }
    assert_eq!(memo.computed(), 3, "a refusal is worked out each time");
    memo.order(&input().graph()).unwrap();
    assert_eq!(memo.computed(), 3, "the order before it is still there");
}

#[test]
fn the_least_recently_used_order_is_dropped_after_eight() {
    let mut memo = OrderMemo::default();
    for index in 0..8 {
        memo.order(&numbered(index).graph()).unwrap();
    }
    memo.order(&numbered(0).graph()).unwrap();
    assert_eq!(memo.computed(), 8, "eight orders are kept");
    memo.order(&numbered(8).graph()).unwrap();
    assert_eq!(memo.computed(), 9);
    memo.order(&numbered(0).graph()).unwrap();
    assert_eq!(memo.computed(), 9, "the order used last stays");
    memo.order(&numbered(1).graph()).unwrap();
    assert_eq!(memo.computed(), 10, "the order unused for longest went");
}
