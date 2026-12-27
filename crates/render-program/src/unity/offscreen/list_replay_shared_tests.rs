use std::sync::Arc;

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{
    DrawRecording, RasterId, RasterPass, TypedOperation, TypedWork,
};

use super::replayed_operation;

#[test]
fn replayed_list_at_another_record_index() {
    let id = RasterId::new(StageId::new("retained", 0), 2);
    let pass = RasterPass {
        id,
        colors: Vec::new(),
        depth: None,
        uses: Arc::new(Vec::new()),
        bindings: Vec::new(),
    };
    let retained = TypedOperation {
        id,
        textures: Arc::new(Vec::new()),
        buffers: Arc::new(Vec::new()),
        work: TypedWork::Draws {
            pass,
            draws: Arc::new(Vec::new()),
        },
        recording: DrawRecording::default(),
    };
    let replayed = replayed_operation(&retained, 7);
    let TypedWork::Draws {
        pass: retained_pass,
        draws: retained_draws,
    } = &retained.work
    else {
        unreachable!();
    };
    let TypedWork::Draws {
        pass: replayed_pass,
        draws: replayed_draws,
    } = &replayed.work
    else {
        unreachable!();
    };

    assert_eq!(replayed.id.occurrence, 7);
    assert_eq!(replayed_pass.id, replayed.id);
    assert_eq!(retained.id, id);
    assert_eq!(retained_pass.id, id);
    assert!(Arc::ptr_eq(&retained.textures, &replayed.textures));
    assert!(Arc::ptr_eq(&retained.buffers, &replayed.buffers));
    assert!(Arc::ptr_eq(&retained_pass.uses, &replayed_pass.uses));
    assert!(Arc::ptr_eq(retained_draws, replayed_draws));
}
