//! Reducer shader declarations.
use super::*;
use worldrunner_render_program::binding::{BindingAddress, BindingSource};

#[test]
fn every_entry_point_reflects_the_source_and_rgba8_destination() {
    for kernel in [
        ReduceKernel::CopyLinear,
        ReduceKernel::CopySrgb,
        ReduceKernel::AverageLinear,
        ReduceKernel::AverageSrgb,
    ] {
        let program = stage(kernel).unwrap();
        let resources = &program.declarations().resources;
        assert_eq!(resources.bindings.len(), 2, "{kernel:?}");
        assert_eq!(
            resources
                .find(BindingAddress { set: 0, binding: 0 })
                .unwrap()
                .source,
            BindingSource::Engine(EngineSemantic::named("level.source")),
        );
        assert_eq!(
            resources
                .find(BindingAddress { set: 0, binding: 1 })
                .unwrap()
                .source,
            BindingSource::Engine(EngineSemantic::named("level.destination")),
        );
    }
}
