//! Repository-authored serialized shader objects for Play fixtures.

use std::path::Path;
use worldrunner_render_program::unity::synthetic;
use worldrunner_unity_serialized::{
    ClassId, SerializedType,
    write::{FileContents, ObjectData},
};

pub(crate) const SHADER_FILE: &str = "Resources/shaders.assets";
pub(crate) const MRT_ID: i64 = 7101;
pub(crate) const COMBINER_ID: i64 = 7102;

pub(crate) fn executable_objects() -> [ObjectData; 2] {
    [
        executable_shader(MRT_ID, &synthetic::shaders::camera_pass_three_outputs()),
        executable_shader(COMBINER_ID, &synthetic::shaders::camera_pass_combining()),
    ]
}

pub(crate) fn write_objects(directory: &Path, file: &str, objects: Vec<ObjectData>) {
    let contents = FileContents {
        version: 22,
        big_endian: false,
        unity_version: "6000.3.15f1".into(),
        target_platform: 19,
        type_trees: false,
        types: vec![SerializedType {
            class_id: ClassId::SHADER,
            stripped: false,
            script_type_index: -1,
            script_id: None,
            old_type_hash: [0; 16],
            type_tree: None,
            dependencies: Vec::new(),
            script_class: None,
        }],
        objects,
        scripts: Vec::new(),
        externals: Vec::new(),
        ref_types: Vec::new(),
        user_information: String::new(),
    };
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents.write().unwrap()).unwrap();
}

pub(crate) fn executable_shader(
    path_id: i64,
    synthetic: &synthetic::SyntheticShader,
) -> ObjectData {
    ObjectData {
        path_id,
        type_index: 0,
        data: synthetic
            .shader
            .write_object(std::slice::from_ref(&synthetic.chunks), false)
            .unwrap(),
    }
}
