use super::base::{ExportScope, NativePrepared, PresentationExport, finish_export};
use std::{cell::Cell, sync::Arc};
use worldrunner_world_simulation::presentation::extraction::WorldRenderPlan;

const SCOPE: ExportScope = ExportScope {
    world: 9,
    viewport: [80, 40],
    glyph_floor: 8,
};

fn plan(red: f64) -> WorldRenderPlan {
    WorldRenderPlan {
        camera: None,
        camera_state: None,
        clear: [red, 0., 0., 1.],
        quads: Vec::new(),
        textures: Default::default(),
    }
}

#[test]
fn same_prepared_frame_reuses_exact_arc_without_reading_rows() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let same = NativePrepared {
        status: 1,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Same(reused) = finish_export(SCOPE, same, Some(&base), || {
        panic!("Same must bypass the quad and coverage copy-out path")
    })
    .unwrap() else {
        panic!("unchanged observation must be Same");
    };
    assert!(Arc::ptr_eq(base.plan(), reused.plan()));
    assert!(reused.shares_mesh_views_with(&base));
}

#[test]
fn inconsistent_same_reply_fails_without_reading_rows() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let same = NativePrepared {
        status: 1,
        token: 17,
        mesh_base: None,
    };
    assert!(finish_export(SCOPE, same, None, || panic!("no exact base to reuse")).is_err());
    let resized = ExportScope {
        viewport: [81, 40],
        ..SCOPE
    };
    let wrong_token = NativePrepared { token: 18, ..same };
    for (scope, reply) in [(resized, same), (SCOPE, wrong_token)] {
        assert!(
            finish_export(scope, reply, Some(&base), || {
                panic!("a scope or token mismatch must fail before reading")
            })
            .is_err()
        );
    }
}

#[test]
fn malformed_prepare_reply_fails_before_copy_out() {
    for reply in [
        NativePrepared {
            status: 0,
            token: 0,
            mesh_base: None,
        },
        NativePrepared {
            status: 2,
            token: 0,
            mesh_base: None,
        },
        NativePrepared {
            status: 3,
            token: 17,
            mesh_base: None,
        },
    ] {
        assert!(
            finish_export(SCOPE, reply, None, || {
                panic!("no rows may be read for an invalid token or status")
            })
            .is_err()
        );
    }
}

#[test]
fn full_reply_reusing_the_submitted_token_fails_before_copy_out() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let reuse = NativePrepared {
        status: 0,
        token: base.token(),
        mesh_base: None,
    };
    assert!(
        finish_export(SCOPE, reuse, Some(&base), || {
            panic!("a Full reply must carry a new nonzero token, never the submitted one")
        })
        .is_err()
    );
}

#[test]
fn changed_reply_reusing_the_submitted_token_fails_before_copy_out() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let reuse = NativePrepared {
        status: 2,
        token: base.token(),
        mesh_base: None,
    };
    assert!(
        finish_export(SCOPE, reuse, Some(&base), || {
            panic!("a Changed reply must carry a new nonzero token, never the submitted one")
        })
        .is_err()
    );
    assert!(
        finish_export(SCOPE, reuse, None, || {
            panic!("a Changed reply reusing the submitted token must fail with or without a base")
        })
        .is_err()
    );
}

#[test]
fn changed_without_a_retained_compatible_base_fails_before_copy_out() {
    let changed = NativePrepared {
        status: 2,
        token: 18,
        mesh_base: None,
    };
    assert!(
        finish_export(SCOPE, changed, None, || {
            panic!("Changed without any retained base has no compatible observation to match")
        })
        .is_err()
    );
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(old) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    for scope in [
        ExportScope {
            viewport: [81, 40],
            ..SCOPE
        },
        ExportScope {
            glyph_floor: 9,
            ..SCOPE
        },
        ExportScope { world: 10, ..SCOPE },
    ] {
        assert!(
            finish_export(scope, changed, Some(&old), || {
                panic!("a Changed reply needs a retained base at the exact requested scope")
            })
            .is_err(),
            "scope {scope:?} has no compatible retained base"
        );
    }
}

#[test]
fn full_on_resize_returns_a_new_token_and_new_plan() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let resized = ExportScope {
        viewport: [81, 40],
        ..SCOPE
    };
    let rebuild = NativePrepared {
        status: 0,
        token: 18,
        mesh_base: None,
    };
    let PresentationExport::Full(scoped) =
        finish_export(resized, rebuild, Some(&base), || Ok(plan(0.5))).unwrap()
    else {
        panic!("a viewport change cannot reuse the old base and must be Full");
    };
    assert_ne!(scoped.token(), base.token());
    assert!(!scoped.shares_mesh_views_with(&base));
    assert!(!Arc::ptr_eq(scoped.plan(), base.plan()));
    assert_eq!(scoped.plan().as_ref(), &plan(0.5));
    let replacement = NativePrepared {
        status: 1,
        token: rebuild.token,
        mesh_base: None,
    };
    let PresentationExport::Same(reused) =
        finish_export(resized, replacement, Some(&scoped), || {
            panic!("the replacement Full frame is reusable at its new scope")
        })
        .unwrap()
    else {
        panic!("the new token is retained at the new scope");
    };
    assert!(Arc::ptr_eq(scoped.plan(), reused.plan()));
}

#[test]
fn changed_prepared_frame_reads_the_authoritative_plan_once() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(old) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("first observation is a full export");
    };
    let reads = Cell::new(0);
    let changed = NativePrepared {
        status: 2,
        token: 18,
        mesh_base: None,
    };
    let PresentationExport::Changed(new) = finish_export(SCOPE, changed, Some(&old), || {
        reads.set(reads.get() + 1);
        Ok(plan(0.5))
    })
    .unwrap() else {
        panic!("compatible mutation must produce Changed");
    };
    assert_eq!(reads.get(), 1);
    assert!(!new.shares_mesh_views_with(&old));
    assert_eq!(new.plan().as_ref(), &plan(0.5));
    assert_eq!(old.plan().as_ref(), &plan(0.25));

    let same = NativePrepared {
        status: 1,
        token: changed.token,
        mesh_base: None,
    };
    let PresentationExport::Same(reused) = finish_export(SCOPE, same, Some(&new), || {
        panic!("the changed native observation is reusable without copy-out")
    })
    .unwrap() else {
        panic!("Changed must retain the new native token");
    };
    assert!(Arc::ptr_eq(new.plan(), reused.plan()));
}

#[test]
fn ui_changes_share_only_the_verified_mesh_rows_and_still_read_the_plan() {
    let full = NativePrepared {
        status: 0,
        token: 17,
        mesh_base: None,
    };
    let PresentationExport::Full(base) =
        finish_export(SCOPE, full, None, || Ok(plan(0.25))).unwrap()
    else {
        panic!("initial export must be Full");
    };
    let ui = NativePrepared {
        status: 2,
        token: 18,
        mesh_base: Some(base.token()),
    };
    let PresentationExport::Changed(changed) =
        finish_export(SCOPE, ui, Some(&base), || Ok(plan(0.5))).unwrap()
    else {
        panic!("UI edits require a fresh plan");
    };
    assert_eq!(changed.plan().as_ref(), &plan(0.5));
    assert!(changed.shares_mesh_views_with(&base));
    let next = NativePrepared {
        token: 19,
        mesh_base: Some(changed.token()),
        ..ui
    };
    assert!(finish_export(SCOPE, next, Some(&base), || panic!("wrong base at read")).is_err());
    let PresentationExport::Changed(second) =
        finish_export(SCOPE, next, Some(&changed), || Ok(plan(0.75))).unwrap()
    else {
        panic!("second UI edit must remain Changed");
    };
    assert!(second.shares_mesh_views_with(&changed));
    assert_eq!(second.plan().as_ref(), &plan(0.75));
    let same = NativePrepared {
        status: 1,
        token: second.token(),
        mesh_base: Some(second.token()),
    };
    let PresentationExport::Same(repeated) = finish_export(SCOPE, same, Some(&second), || {
        panic!("Same must skip copying")
    })
    .unwrap() else {
        panic!("an unchanged UI export must be reusable");
    };
    assert!(repeated.shares_mesh_views_with(&second));
    assert!(Arc::ptr_eq(repeated.plan(), second.plan()));
    let fallback = NativePrepared { token: 20, ..full };
    let PresentationExport::Full(fresh) =
        finish_export(SCOPE, fallback, Some(&changed), || Ok(plan(0.75))).unwrap()
    else {
        panic!("rejected update must recover with fresh rows");
    };
    assert!(!fresh.shares_mesh_views_with(&changed));
    assert!(!fresh.shares_mesh_views_with(&second));
}
