use super::{ComputeDispatch, GameComputeSequence};
use crate::compositor::game::compute::GameComputeSpec;
use worldrunner_render_post::{FrameError, GameFeatureId, GamePassId, ResourceRef};

const IMAGE: ResourceRef = ResourceRef::new("ordered.image");
const PASS: GamePassId = GamePassId {
    feature: GameFeatureId::new("ordered"),
    pass: "compute",
    index: 0,
};

fn dispatch(read: ResourceRef) -> [ComputeDispatch; 1] {
    [ComputeDispatch::new(0, "consumer", [1, 1, 1]).reading([read])]
}

#[test]
fn whole_layer_read_covers_all_mips_but_mip_read_covers_only_its_mip() {
    let mip_zero = ResourceRef { mip: 0, ..IMAGE };
    let mip_one = ResourceRef { mip: 1, ..IMAGE };
    let dispatches = dispatch(mip_one);
    let exact_mip = GameComputeSpec::new(PASS).reading_mips([mip_zero]);
    assert_eq!(
        GameComputeSequence::validate_order(&dispatches, &exact_mip.reads, &exact_mip.mip_reads),
        Err(FrameError::MissingProducer(mip_one))
    );

    let whole_layer = GameComputeSpec::new(PASS).reading([IMAGE]);
    assert_eq!(
        GameComputeSequence::validate_order(
            &dispatches,
            &whole_layer.reads,
            &whole_layer.mip_reads
        ),
        Ok(())
    );
}

#[test]
fn dispatch_refuses_program_index_outside_program_table() {
    let dispatches = [ComputeDispatch::new(2, "invalid program", [1, 1, 1])];
    let error = GameComputeSequence::validate_programs(&dispatches, 2).unwrap_err();
    assert!(error.to_string().contains("dispatch invalid program"));
    assert!(error.to_string().contains("program 2"));
}

#[test]
fn a_missing_frame_import_names_the_dispatch_and_import() {
    let dispatch = ComputeDispatch::new(0, "final dispatch", [1, 1, 1])
        .importing_each_frame([super::DispatchFrameImport::new("opaque snapshot")]);
    let error = GameComputeSequence::resolve_imports(&dispatch, &[]).unwrap_err();
    assert!(error.to_string().contains("final dispatch"));
    assert!(error.to_string().contains("opaque snapshot"));
}

#[test]
fn derived_writes_are_unique_in_first_write_order() {
    let mip_one = ResourceRef { mip: 1, ..IMAGE };
    let writes = GameComputeSequence::derived_writes(&[
        ComputeDispatch::new(0, "first", [1, 1, 1]).writing([IMAGE, mip_one]),
        ComputeDispatch::new(0, "later", [1, 1, 1]).writing([IMAGE]),
    ]);
    assert_eq!(writes, vec![IMAGE, mip_one]);
}
