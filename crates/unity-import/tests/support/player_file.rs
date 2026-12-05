use std::path::Path;

use worldrunner_unity_serialized::{
    ClassId, External, SerializedType,
    object::PPtr,
    write::{FileContents, ObjectData},
};

pub fn ptr(file_id: i32, path_id: i64) -> PPtr {
    PPtr { file_id, path_id }
}

pub fn object(types: &[ClassId], path_id: i64, class_id: ClassId, data: Vec<u8>) -> ObjectData {
    let type_index = types
        .iter()
        .position(|&candidate| candidate == class_id)
        .unwrap();
    ObjectData {
        path_id,
        type_index: i32::try_from(type_index).unwrap(),
        data,
    }
}

pub fn write_file(
    dir: &Path,
    name: &str,
    types: &[ClassId],
    script_id: Option<[u8; 16]>,
    objects: Vec<ObjectData>,
    externals: &[&str],
) {
    let serialized_types = types
        .iter()
        .copied()
        .map(|class_id| SerializedType {
            class_id,
            stripped: false,
            script_type_index: -1,
            script_id: (class_id == ClassId::MONO_BEHAVIOUR)
                .then_some(script_id)
                .flatten(),
            old_type_hash: [0; 16],
            type_tree: None,
            dependencies: Vec::new(),
            script_class: None,
        })
        .collect();
    let contents = FileContents {
        version: 22,
        big_endian: false,
        unity_version: "6000.3.15f1".into(),
        target_platform: 19,
        type_trees: false,
        types: serialized_types,
        objects,
        scripts: Vec::new(),
        externals: externals
            .iter()
            .map(|path| External {
                guid: [0; 16],
                kind: 0,
                path: (*path).into(),
            })
            .collect(),
        ref_types: Vec::new(),
        user_information: String::new(),
    };
    std::fs::write(dir.join(name), contents.write().unwrap()).unwrap();
}
