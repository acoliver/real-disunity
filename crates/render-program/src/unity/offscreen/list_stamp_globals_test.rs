//! How a kept list answers changed global values and revisions.

use super::*;

#[test]
fn global_revisions_gate_exact_reuse_and_keep_per_list_read_checks() {
    let (mut frame, record) = revision_frame(7);
    frame.globals = Arc::new(GlobalState {
        revision: 17,
        ..GlobalState::default()
    });
    let value = |globals: &mut GlobalState, amount| {
        globals
            .values
            .values
            .set("_Tint", crate::properties::PropertyValue::Float(amount));
    };
    value(Arc::make_mut(&mut frame.globals), 0.25);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let reads = |name: &str| {
        GlobalReads::Names(Box::new(super::super::super::list_globals::ReadNames {
            values: BTreeSet::from([name.to_owned()]),
            constants: BTreeSet::from([name.to_owned()]),
            ..Default::default()
        }))
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        reads("_Tint"),
    )
    .unwrap();
    let mut same_revision = frame.globals.as_ref().clone();
    value(&mut same_revision, 0.75);
    let mut same_memo = Interned::default();
    assert_eq!(
        stamp.validate(&env, &mut same_memo, (&record, &same_revision)),
        Ok(Verdict::Exact)
    );
    assert_eq!(same_memo.diff_computes, 0);

    let mut changed = frame.globals.as_ref().clone();
    changed.revision = 18;
    value(&mut changed, 0.5);
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
        Ok(Verdict::Repack)
    );
    let unread_stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        reads("_Other"),
    )
    .unwrap();
    assert_eq!(
        unread_stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
        Ok(Verdict::Exact)
    );

    let mut zero = frame.globals.as_ref().clone();
    zero.revision = 0;
    let mut zero_memo = Interned::default();
    assert_eq!(
        stamp.validate(&env, &mut zero_memo, (&record, &zero)),
        Ok(Verdict::Exact)
    );
    assert_eq!(zero_memo.diff_computes, 1);
}

#[test]
fn unknown_global_reads_replay_only_when_every_global_is_equal() {
    let (mut frame, record) = revision_frame(7);
    let globals = Arc::make_mut(&mut frame.globals);
    globals.revision = 17;
    globals.keywords.push("_FOG".to_owned());
    set_float(&mut globals.values, "_Tint", 0.25);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    for revision in [18, 0] {
        let mut equal = frame.globals.as_ref().clone();
        equal.revision = revision;
        let mut memo = Interned::default();
        for _ in 0..2 {
            assert_eq!(
                stamp.validate(&env, &mut memo, (&record, &equal)),
                Ok(Verdict::Exact),
                "equal globals under revision {revision}"
            );
        }
        assert_eq!(memo.diff_computes, 1);
    }

    let edits: [fn(&mut GlobalState); 4] = [
        |globals| set_float(&mut globals.values, "_Tint", 0.5),
        |globals| globals.keywords.clear(),
        |globals| {
            globals.values.none_textures.insert("_Mask".to_owned());
        },
        |globals| {
            let why = "not loaded".to_owned();
            globals.values.stand_ins.insert("_Mask".to_owned(), why);
        },
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut changed = frame.globals.as_ref().clone();
        changed.revision = 18;
        edit(&mut changed);
        assert_eq!(
            stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
            Err(StampMismatch::Globals(super::GlobalsMismatch::Reads)),
            "edit {index}"
        );
    }
}

#[test]
fn revision_zero_takes_the_value_path() {
    let (frame, record) = revision_frame(0);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = capture_stamp(frame, &record);
    list_values::take_layer_compares();
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::Exact)
    );
    assert!(
        list_values::take_layer_compares() > 0,
        "revision 0 must compare layer values"
    );
    let mut changed = (*frame).clone();
    set_float(
        Arc::make_mut(&mut changed.renderers.get_mut(&RendererId(9)).unwrap().block),
        "_Tint",
        0.5,
    );
    let env = env_leaked(leak_frame(changed));
    assert!(
        stamp
            .validate(&env, &mut Interned::default(), (&record, &frame.globals))
            .is_err(),
        "a value change under revision 0 is refused, not identified"
    );
}
