//! The terrain material arrays and declared resources are tracked by the device census.
//! A capacity below an array's physical bytes refuses it by name without creating storage.
use super::fixture::{Rig, SIZE};
use super::lent_terrain_game::{
    Ask, CHANNELS, Clear, Factory, KEPT, OUT, Run, Script, Seen, layered_scene, run,
};
use std::sync::{Arc, Mutex};
use worldrunner_render_plan::RenderScene;
use worldrunner_render_scene::{
    compositor::{
        GameBufferDeclaration, GameBufferUsage, GamePasses, GameResourceError,
        TerrainMaterialArrayError, TerrainMaterialChannel,
    },
    test_support::SceneTestSession,
};

const LABEL: &str = "engine terrain material array";
/// Four layers of 2 by 2 texels of four bytes with a 1 by 1 mip of four bytes more.
const ALBEDO_BYTES: u64 = 4 * (16 + 4);
/// The same four layers in one byte a texel.
const HEIGHT_BYTES: u64 = 4 * (4 + 1);
const ALBEDO: TerrainMaterialChannel = CHANNELS[0];
const HEIGHT: TerrainMaterialChannel = CHANNELS[2];

/// What the runtime ledger of factory `factory` holds.
fn held(factory: usize) -> u64 {
    KEPT.with_borrow(|kept| kept.resources[factory].runtime().live_bytes())
}

/// Asks the game of `run` for one array and returns the answer.
fn ask(
    run: &mut Run,
    channel: TerrainMaterialChannel,
    layers: &[u8],
) -> Result<(), TerrainMaterialArrayError> {
    run.script.lock().unwrap().requests = vec![(channel, layers.to_vec())];
    run.rig.render().unwrap();
    run.seen.lock().unwrap().refusals.pop().unwrap()
}

fn memory_error(bytes: u64, free: u64) -> TerrainMaterialArrayError {
    TerrainMaterialArrayError::Budget(GameResourceError::Memory(
        worldrunner_render_gpu::census::MemoryRefusal {
            owner: LABEL.to_owned(),
            class: worldrunner_render_gpu::census::ResourceClass::Texture,
            bytes,
            free,
            cause: None,
        },
    ))
}

/// States a capacity that leaves `bytes` free beside what the census holds once a frame has
/// been rendered, so the frame's own resources are counted before the room is measured.
fn leave_free(run: &mut Run, bytes: u64) {
    run.rig.render().unwrap();
    let census = run.rig.context.submission().census();
    let held = census.capacity().map_or_else(
        || u64::try_from(census.snapshot().total()).unwrap(),
        |capacity| capacity - census.free().unwrap(),
    );
    census.set_capacity(held + bytes);
}

#[test]
fn an_array_beyond_the_census_is_refused_and_nothing_stays_held() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut run = run(&layered_scene(0), Ask::Refusals);
    leave_free(&mut run, ALBEDO_BYTES - 1);
    let (ledger, census) = (held(0), run.texture_bytes());

    assert_eq!(
        ask(&mut run, ALBEDO, &[0, 1, 2, 3]),
        Err(memory_error(ALBEDO_BYTES, ALBEDO_BYTES - 1))
    );
    assert_eq!(held(0), ledger, "a refused array holds nothing");
    assert_eq!(run.texture_bytes(), census, "a refused array is never made");

    assert_eq!(
        ask(&mut run, HEIGHT, &[0, 1, 2, 3]),
        Ok(()),
        "a smaller array that fits is still lent"
    );
}

#[test]
fn building_an_array_holds_exactly_its_physical_bytes() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut run = run(&layered_scene(0), Ask::Refusals);
    let (ledger, census) = (held(0), run.texture_bytes());

    assert_eq!(ask(&mut run, ALBEDO, &[0, 1, 2, 3]), Ok(()));
    assert_eq!(held(0), ledger);
    assert_eq!(run.texture_bytes(), census + ALBEDO_BYTES, "as the census");

    assert_eq!(ask(&mut run, ALBEDO, &[0, 1, 2, 3]), Ok(()));
    assert_eq!(
        held(0),
        ledger,
        "a cached array is tracked only in the device census"
    );

    assert_eq!(ask(&mut run, HEIGHT, &[0, 1, 2, 3]), Ok(()));
    assert_eq!(held(0), ledger, "the census tracks the array");
    assert_eq!(
        run.texture_bytes(),
        census + ALBEDO_BYTES + HEIGHT_BYTES,
        "each physical array is counted once"
    );
}

#[test]
fn dropping_an_array_returns_its_bytes() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut run = run(&layered_scene(0), Ask::Refusals);
    let ledger = held(0);
    let census = run.texture_bytes();
    assert_eq!(ask(&mut run, ALBEDO, &[0, 1, 2, 3]), Ok(()));
    assert_eq!(ask(&mut run, HEIGHT, &[0, 1, 2, 3]), Ok(()));
    let with_arrays = run.texture_bytes();
    assert_eq!(with_arrays, census + ALBEDO_BYTES + HEIGHT_BYTES);
    assert_eq!(held(0), ledger, "the census tracks the array");

    run.append_texture();
    run.rig.render().unwrap();
    assert!(
        run.texture_bytes() < with_arrays,
        "appending drops the arrays"
    );

    assert_eq!(ask(&mut run, ALBEDO, &[0, 1, 2, 3]), Ok(()));
    assert!(run.texture_bytes() > census, "a new array is counted again");
    run.replace_scene(&layered_scene(2));
    run.rig.render().unwrap();
    assert_eq!(held(0), ledger, "another scene drops the arrays");
}

#[test]
fn declared_resources_and_arrays_share_the_census() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut run = run(&layered_scene(0), Ask::Refusals);
    let ledger = held(0);
    let room = HEIGHT_BYTES * 2;
    let fill: u64 = 1 << 16;
    leave_free(&mut run, fill + room);
    let filler = vec![0u8; usize::try_from(fill).unwrap()];
    KEPT.with_borrow(|kept| {
        kept.resources[0]
            .declare_buffer(&GameBufferDeclaration {
                label: "filler",
                usage: GameBufferUsage::Storage,
                contents: &filler,
            })
            .unwrap();
    });
    assert_eq!(held(0), ledger, "the census owns buffer accounting");

    let free = run.rig.context.submission().census().free().unwrap();
    assert_eq!(
        ask(&mut run, ALBEDO, &[0, 1, 2, 3]),
        Err(memory_error(ALBEDO_BYTES, free)),
        "the declared resource leaves too little for the array"
    );
    assert_eq!(ask(&mut run, HEIGHT, &[0, 1, 2, 3]), Ok(()));
    assert_eq!(
        held(0),
        ledger,
        "the census owns buffer and texture accounting"
    );

    let refused = KEPT.with_borrow(|kept| {
        kept.resources[0].declare_buffer(&GameBufferDeclaration {
            label: "late",
            usage: GameBufferUsage::Storage,
            contents: &vec![0u8; usize::try_from(HEIGHT_BYTES).unwrap() + 4],
        })
    });
    let error = refused.unwrap_err();
    assert!(
        matches!(&error, GameResourceError::Memory(refusal)
            if refusal.owner == "late" && refusal.bytes == HEIGHT_BYTES + 4),
        "{error}"
    );
}

/// The renderer of two factories, the second owning no target, each with its own script and
/// record of what it was answered.
struct Pair {
    run: Run,
    second: Arc<Mutex<Script>>,
    second_seen: Arc<Mutex<Seen>>,
}

fn two_factories(scene: &RenderScene) -> Pair {
    let (script, seen): (Arc<Mutex<Script>>, Arc<Mutex<Seen>>) = (Arc::default(), Arc::default());
    let (second, second_seen): (Arc<Mutex<Script>>, Arc<Mutex<Seen>>) =
        (Arc::default(), Arc::default());
    let first = Factory {
        name: OUT,
        owns_target: true,
        ask: Ask::Refusals,
        script: script.clone(),
        seen: seen.clone(),
    };
    let other = Factory {
        name: "lent.second",
        owns_target: false,
        ask: Ask::Refusals,
        script: second.clone(),
        seen: second_seen.clone(),
    };
    let rig = Rig::new(scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new()
            .with(Arc::new(first))
            .with(Arc::new(other));
    });
    Pair {
        run: Run { rig, script, seen },
        second,
        second_seen,
    }
}

impl Pair {
    /// Has the first factory, then the second, ask for the albedo array in a frame each.
    fn both_ask(&mut self) -> Result<(), TerrainMaterialArrayError> {
        let request = vec![(ALBEDO, vec![0, 1, 2, 3])];
        self.run
            .script
            .lock()
            .unwrap()
            .requests
            .clone_from(&request);
        self.run.rig.render().unwrap();
        self.second.lock().unwrap().requests = request;
        self.run.rig.render().unwrap();
        self.second_seen.lock().unwrap().refusals.pop().unwrap()
    }
}

#[test]
fn factories_sharing_an_array_count_its_physical_bytes_once() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut pair = two_factories(&layered_scene(0));
    let ledgers = [held(0), held(1)];
    let census = pair.run.texture_bytes();

    assert_eq!(pair.both_ask(), Ok(()));
    assert_eq!(held(0), ledgers[0]);
    assert_eq!(held(1), ledgers[1]);
    assert_eq!(pair.run.texture_bytes(), census + ALBEDO_BYTES, "one array");

    pair.run.replace_scene(&layered_scene(1));
    pair.run.rig.render().unwrap();
    assert_eq!(
        [held(0), held(1)],
        ledgers,
        "both charges left with the array"
    );
}

#[test]
fn a_factory_past_the_census_is_refused_a_shared_array() {
    let _session = SceneTestSession::acquire();
    let _clear = Clear;
    let mut pair = two_factories(&layered_scene(0));
    leave_free(&mut pair.run, ALBEDO_BYTES - 1);
    let ledgers = [held(0), held(1)];

    assert_eq!(
        pair.both_ask(),
        Err(memory_error(ALBEDO_BYTES, ALBEDO_BYTES - 1))
    );
    assert_eq!(held(1), ledgers[1], "the refused factory holds nothing");
}
