use super::*;

fn module(source: StageSource) -> StageModule {
    StageModule {
        source,
        entry_point: "main".into(),
        kind: StageKind::Compute,
    }
}

fn spirv() -> Vec<u32> {
    let source = r#"
        @group(0) @binding(2) var<storage, read> first: array<u32>;
        @group(0) @binding(5) var<storage, read> second: array<u32>;
        @group(3) @binding(7) var<storage, read> third: array<u32>;
        @compute @workgroup_size(1) fn main() {
            let a = first[0]; let b = second[0]; let c = third[0];
        }
    "#;
    let module = naga::front::wgsl::parse_str(source).unwrap();
    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap();
    naga::back::spv::write_vec(&module, &info, &naga::back::spv::Options::default(), None).unwrap()
}

#[test]
fn moves_only_matching_descriptor_set_literals_and_preserves_stage() {
    let words = spirv();
    let original = module(StageSource::SpirV(words.clone().into()));
    let moved = original.with_set_moved(0, 1).unwrap();
    let StageSource::SpirV(moved_words) = &moved.source else {
        panic!()
    };
    let mut expected = words.clone();
    for inst in crate::spirv::instructions(&words) {
        if crate::spirv::opcode(inst) == 71 && inst.len() == 4 && inst[2] == 34 && inst[3] == 0 {
            let start = inst.as_ptr() as usize - words.as_ptr() as usize;
            expected[start / 4 + 3] = 1;
        }
    }
    assert_eq!(&**moved_words, expected);
    assert_eq!(original.source, StageSource::SpirV(words.into()));
    assert_eq!(moved.entry_point, original.entry_point);
    assert_eq!(moved.kind, original.kind);
    let before = StageProgram::new(original.clone(), StageDeclarations::default()).unwrap();
    let after = StageProgram::new(moved, StageDeclarations::default()).unwrap();
    let mut before_resources = before
        .resources
        .iter()
        .map(|r| (r.name.as_str(), r.set, r.binding))
        .collect::<Vec<_>>();
    let mut after_resources = after
        .resources
        .iter()
        .map(|r| (r.name.as_str(), r.set, r.binding))
        .collect::<Vec<_>>();
    before_resources.sort_unstable();
    after_resources.sort_unstable();
    assert_eq!(
        before_resources,
        [("first", 0, 2), ("second", 0, 5), ("third", 3, 7)]
    );
    assert_eq!(
        after_resources,
        [("first", 1, 2), ("second", 1, 5), ("third", 3, 7)]
    );
}

#[test]
fn refuses_malformed_header_wgsl_and_occupied_destination() {
    for bad in [vec![1, 2, 3], vec![0x0723_0203, 0, 0, 1, 0, 0x0004_0047, 1]] {
        assert!(
            module(StageSource::SpirV(bad.into()))
                .with_set_moved(0, 1)
                .is_err()
        );
    }
    assert!(
        module(StageSource::Wgsl(
            "@compute @workgroup_size(1) fn main() {}".into()
        ))
        .with_set_moved(0, 1)
        .is_err()
    );
    assert!(
        module(StageSource::SpirV(spirv().into()))
            .with_set_moved(0, 3)
            .is_err()
    );
}
