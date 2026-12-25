use worldrunner_unity_serialized::{ClassId, write::ObjectData};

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
