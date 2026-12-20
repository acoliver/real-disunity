//! Claims about the object forward path that need no byte comparison.

/// Every key's program registers against the declared layouts of every forward context, and the
/// set-1 bindings the entry points derive are the eleven the material declares, so one prepared
/// set per material serves every key.
#[test]
fn object_programs_register_for_every_key_in_every_context_with_one_material_layout() {
    use crate::dynamic::capture_tests::{CONFIGS, build, context, supported};
    use crate::object::layout::GeometryLayout;
    use crate::pipeline::PipelineKey;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for config in CONFIGS.iter().filter(|config| supported(&context, config)) {
        let built = build(context.device(), config);
        let objects = built.pipelines.object_context();
        objects.family().with_objects(
            crate::terrain::program::RuntimeTarget {
                device: context.device(),
                authority: context.submission(),
            },
            |runtime| {
                let mut layout = None;
                for key in PipelineKey::ALL {
                    let program = objects
                        .program(runtime, key, GeometryLayout::Static)
                        .unwrap_or_else(|error| {
                            panic!("{} {key:?}: {error}", config.name);
                        });
                    let bindings: Vec<u32> = program
                        .layout()
                        .slots()
                        .iter()
                        .filter(|slot| slot.set == 1)
                        .map(|slot| slot.binding)
                        .collect();
                    assert_eq!(
                        bindings,
                        (0..=10).collect::<Vec<_>>(),
                        "{} {key:?}: the set-1 bindings the entry points use",
                        config.name
                    );
                    let found = program.set_layout(1).expect("set 1 has bindings").clone();
                    assert!(
                        layout.get_or_insert_with(|| found.clone()) == &found,
                        "{} {key:?}: set 1 has another layout than key 0's",
                        config.name
                    );
                }
            },
        );
    }
}

/// A key's features are the five axes of its pipeline, so 32 keys are 32 feature sets and the
/// fragment entry point follows from the key.
#[test]
fn the_features_of_a_key_name_its_axes_and_are_distinct() {
    use crate::pipeline::PipelineKey;
    use std::collections::BTreeSet;
    let sets: BTreeSet<_> = PipelineKey::ALL.iter().map(|key| key.features()).collect();
    assert_eq!(sets.len(), 32);
    for key in PipelineKey::ALL {
        let features = key.features();
        let named = |name: &str| {
            features.contains(&worldrunner_render_program::variant::FeatureId::new(name))
        };
        assert_eq!(named("MASKED"), key.masked);
        assert_eq!(named("DOUBLE_SIDED"), key.double_sided);
        assert_eq!(named("RELIEF"), key.relief);
        assert_eq!(named("IMPOSTOR"), key.sampling.is_impostor());
        assert_eq!(
            named("COVERAGE_MULTISAMPLE"),
            key.coverage == crate::pipeline::MaskCoverage::Multisample
        );
        let entry = key.fragment_entry();
        assert_eq!(entry.contains("relief"), key.relief);
        assert_eq!(entry.ends_with("masked"), key.masked);
    }
}
